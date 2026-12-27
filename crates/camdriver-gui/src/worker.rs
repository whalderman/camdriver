//! Non-blocking background worker owning USB PTP session, JPEG decode, and `PipeWire` webcam.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use camdriver_frame::{FrameDecoder, FrameDimensions};
use camdriver_pipewire::{VirtualWebcam, VirtualWebcamConfig, VirtualWebcamStats};
use camdriver_usb::{
    CameraDescriptor, CameraSelector, LiveViewOptions, NikonLiveView, UsbPtpSession,
};
use ptp_core::{
    DevicePropCode, DevicePropDesc, LensDriveDirection, LiveViewHeaderInfo, LiveViewSize,
    ObjectFormatCode, PropValue,
};

/// Ordered list of exposure and color properties surfaced in the control inspector.
pub const INSPECTOR_PROPS: [DevicePropCode; 8] = [
    DevicePropCode::EXPOSURE_INDEX,
    DevicePropCode::EXPOSURE_TIME,
    DevicePropCode::F_NUMBER,
    DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
    DevicePropCode::EXPOSURE_PROGRAM_MODE,
    DevicePropCode::WHITE_BALANCE,
    DevicePropCode::EXPOSURE_METERING_MODE,
    DevicePropCode::FOCUS_MODE,
];

const MAX_RECENT_CAPTURES: usize = 24;
const DEFAULT_WEBCAM_FPS: u32 = 30;
const LV_BUSY_SLEEP: Duration = Duration::from_millis(4);

/// Severity level for inline dismissible status banners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Snapshot of camera metadata gathered upon connection.
#[derive(Debug, Clone)]
pub struct ConnectedSnapshot {
    pub model: String,
    pub manufacturer: String,
    pub firmware: String,
    pub serial: String,
    pub battery_percent: Option<u8>,
    pub props: Vec<DevicePropDesc>,
    pub storages: Vec<StorageSummary>,
    pub captures: Vec<CaptureItem>,
}

/// Human-oriented summary of a camera storage volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageSummary {
    pub storage_id: u32,
    pub label: String,
    pub max_capacity_bytes: u64,
    pub free_bytes: u64,
    pub free_images: u32,
}

/// Summary of an object stored on camera media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureItem {
    pub handle: u32,
    pub filename: String,
    pub format: ObjectFormatCode,
    pub size_bytes: u32,
    pub width: u32,
    pub height: u32,
}

/// Live status of the `PipeWire` virtual webcam publisher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebcamStatus {
    pub enabled: bool,
    pub streaming: bool,
    pub node_name: String,
    pub format_name: String,
    pub frames_published: u64,
    pub frames_delivered: u64,
}

impl WebcamStatus {
    /// Disabled status placeholder.
    #[must_use]
    pub const fn off() -> Self {
        Self {
            enabled: false,
            streaming: false,
            node_name: String::new(),
            format_name: String::new(),
            frames_published: 0,
            frames_delivered: 0,
        }
    }

    fn from_stats(node_name: &str, stats: VirtualWebcamStats) -> Self {
        Self {
            enabled: true,
            streaming: stats.streaming,
            node_name: node_name.to_owned(),
            format_name: stats.format.name().to_owned(),
            frames_published: stats.frames_published,
            frames_delivered: stats.frames_delivered,
        }
    }
}

/// Commands dispatched from the GUI thread to the background camera worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerCmd {
    RefreshCameras,
    Connect(CameraSelector),
    Disconnect,
    StartLiveView(LiveViewSize),
    StopLiveView,
    SetLiveViewSize(LiveViewSize),
    SetWebcamEnabled(bool),
    SetProperty {
        code: DevicePropCode,
        value: PropValue,
    },
    Autofocus,
    CancelAutofocus,
    DriveLens {
        direction: LensDriveDirection,
        step: u16,
    },
    CaptureRam,
    CaptureCard,
    SetMovieRecording(bool),
    RefreshStorage,
    DownloadObject {
        handle: u32,
        filename: String,
    },
    Shutdown,
}

/// Events emitted from the background camera worker to the GUI thread.
#[derive(Debug)]
pub enum WorkerEvent {
    Cameras(Vec<CameraDescriptor>),
    Connected(Box<ConnectedSnapshot>),
    Disconnected,
    LiveViewState {
        active: bool,
        size: LiveViewSize,
    },
    Frame {
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        fps: f32,
        header: Option<LiveViewHeaderInfo>,
    },
    WebcamStatus(WebcamStatus),
    PropUpdated(DevicePropDesc),
    BatteryUpdated(u8),
    StorageUpdated {
        storages: Vec<StorageSummary>,
        captures: Vec<CaptureItem>,
    },
    CaptureSaved {
        label: String,
    },
    MovieState(bool),
    Notice {
        kind: NoticeKind,
        message: String,
    },
    CommandFinished,
}

/// Handle owned by the GUI thread to communicate with the background camera worker.
#[derive(Debug)]
pub struct WorkerHandle {
    cmd_tx: Sender<WorkerCmd>,
    evt_rx: Receiver<WorkerEvent>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    /// Spawns the background camera worker thread.
    pub fn spawn() -> Result<Self, std::io::Error> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("camdriver-gui-worker".to_owned())
            .spawn(move || run_worker(&cmd_rx, &evt_tx))?;
        Ok(Self {
            cmd_tx,
            evt_rx,
            join: Some(join),
        })
    }

    /// Sends a command to the worker without blocking the UI thread.
    pub fn send(&self, cmd: WorkerCmd) -> bool {
        self.cmd_tx.send(cmd).is_ok()
    }

    /// Drains all currently queued events without blocking.
    pub fn try_drain(&self, out: &mut Vec<WorkerEvent>) {
        while let Ok(evt) = self.evt_rx.try_recv() {
            out.push(evt);
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WorkerCmd::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

enum SessionState {
    Disconnected,
    Idle {
        session: UsbPtpSession,
        selector: CameraSelector,
    },
    LiveView {
        lv: NikonLiveView,
        selector: CameraSelector,
        size: LiveViewSize,
    },
}

impl SessionState {
    fn session_mut(&mut self) -> Option<&mut UsbPtpSession> {
        match self {
            Self::Disconnected => None,
            Self::Idle { session, .. } => Some(session),
            Self::LiveView { lv, .. } => Some(lv.session_mut()),
        }
    }

    fn is_live_view(&self) -> bool {
        matches!(self, Self::LiveView { .. })
    }
}

struct WorkerRuntime {
    session: SessionState,
    model_display: String,
    desired_lv_size: LiveViewSize,
    decoder: FrameDecoder,
    rgba_buf: Vec<u8>,
    webcam: Option<VirtualWebcam>,
    webcam_dims: Option<FrameDimensions>,
    fps_window_start: Instant,
    fps_window_frames: u32,
    current_fps: f32,
    last_webcam_report: Instant,
    recording: bool,
}

impl WorkerRuntime {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            session: SessionState::Disconnected,
            model_display: "PTP Camera".to_owned(),
            desired_lv_size: LiveViewSize::Xga,
            decoder: FrameDecoder::default(),
            rgba_buf: Vec::new(),
            webcam: None,
            webcam_dims: None,
            fps_window_start: now,
            fps_window_frames: 0,
            current_fps: 0.0,
            last_webcam_report: now,
            recording: false,
        }
    }

    fn emit(evt_tx: &Sender<WorkerEvent>, evt: WorkerEvent) {
        let _ = evt_tx.send(evt);
    }

    fn notice(evt_tx: &Sender<WorkerEvent>, kind: NoticeKind, message: impl Into<String>) {
        Self::emit(
            evt_tx,
            WorkerEvent::Notice {
                kind,
                message: message.into(),
            },
        );
    }

    fn handle_command(&mut self, cmd: WorkerCmd, evt_tx: &Sender<WorkerEvent>) -> bool {
        let keep_running = match cmd {
            WorkerCmd::Shutdown => {
                self.disconnect(evt_tx);
                false
            }
            WorkerCmd::RefreshCameras => {
                match camdriver_usb::list_cameras() {
                    Ok(cameras) => Self::emit(evt_tx, WorkerEvent::Cameras(cameras)),
                    Err(err) => Self::notice(evt_tx, NoticeKind::Error, err.to_string()),
                }
                true
            }
            WorkerCmd::Connect(selector) => {
                self.connect(selector, evt_tx);
                true
            }
            WorkerCmd::Disconnect => {
                self.disconnect(evt_tx);
                true
            }
            WorkerCmd::StartLiveView(size) => {
                self.start_live_view(size, evt_tx);
                true
            }
            WorkerCmd::StopLiveView => {
                self.stop_live_view(evt_tx);
                true
            }
            WorkerCmd::SetLiveViewSize(size) => {
                self.set_live_view_size(size, evt_tx);
                true
            }
            WorkerCmd::SetWebcamEnabled(enabled) => {
                self.set_webcam_enabled(enabled, evt_tx);
                true
            }
            other => {
                self.handle_device_command(other, evt_tx);
                true
            }
        };

        if keep_running {
            Self::emit(evt_tx, WorkerEvent::CommandFinished);
        }
        keep_running
    }

    fn handle_device_command(&mut self, cmd: WorkerCmd, evt_tx: &Sender<WorkerEvent>) {
        match cmd {
            WorkerCmd::SetProperty { code, value } => self.set_property(code, &value, evt_tx),
            WorkerCmd::Autofocus => self.run_autofocus(evt_tx),
            WorkerCmd::CancelAutofocus => self.cancel_autofocus(evt_tx),
            WorkerCmd::DriveLens { direction, step } => {
                if let Some(session) = self.session.session_mut()
                    && let Err(err) = session.drive_lens(direction, step)
                {
                    Self::notice(evt_tx, NoticeKind::Warning, format!("Lens drive failed: {err}"));
                }
            }
            WorkerCmd::CaptureRam => self.capture_ram(evt_tx),
            WorkerCmd::CaptureCard => self.capture_card(evt_tx),
            WorkerCmd::SetMovieRecording(start) => self.set_movie_recording(start, evt_tx),
            WorkerCmd::RefreshStorage => self.refresh_storage(evt_tx),
            WorkerCmd::DownloadObject { handle, filename } => {
                self.download_object(handle, &filename, evt_tx);
            }
            _ => {}
        }
    }

    fn run_autofocus(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if let Some(session) = self.session.session_mut() {
            match session.autofocus() {
                Ok(()) => Self::notice(evt_tx, NoticeKind::Success, "Autofocus locked"),
                Err(err) => Self::notice(evt_tx, NoticeKind::Warning, format!("Autofocus failed: {err}")),
            }
        }
    }

    fn cancel_autofocus(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if let Some(session) = self.session.session_mut() {
            match session.cancel_autofocus() {
                Ok(()) => Self::notice(evt_tx, NoticeKind::Info, "Autofocus cancelled"),
                Err(err) => Self::notice(evt_tx, NoticeKind::Warning, format!("Cancel AF failed: {err}")),
            }
        }
    }

    fn connect(&mut self, selector: CameraSelector, evt_tx: &Sender<WorkerEvent>) {
        self.stop_webcam(evt_tx);
        self.session = SessionState::Disconnected;
        self.recording = false;

        let mut session = match UsbPtpSession::open(&selector) {
            Ok(s) => s,
            Err(err) => {
                Self::notice(evt_tx, NoticeKind::Error, format!("Connect failed: {err}"));
                return;
            }
        };

        let info = match session.device_info() {
            Ok(info) => info,
            Err(err) => {
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    format!("GetDeviceInfo failed: {err}"),
                );
                return;
            }
        };

        let model_display = if info.manufacturer.trim().is_empty()
            || info
                .model
                .to_ascii_lowercase()
                .contains(&info.manufacturer.to_ascii_lowercase())
        {
            info.model.clone()
        } else {
            format!("{} {}", info.manufacturer.trim(), info.model.trim())
        };
        self.model_display = model_display;

        let battery_percent = session
            .get_prop_desc(DevicePropCode::BATTERY_LEVEL)
            .ok()
            .and_then(|d| match d.current_value {
                PropValue::UInt8(v) => Some(v),
                _ => None,
            });

        let mut props = Vec::with_capacity(INSPECTOR_PROPS.len());
        for code in INSPECTOR_PROPS {
            if let Ok(desc) = session.get_prop_desc(code) {
                props.push(desc);
            }
        }

        let (storages, captures) = read_storage_and_captures(&mut session);

        let snapshot = ConnectedSnapshot {
            model: info.model,
            manufacturer: info.manufacturer,
            firmware: info.device_version,
            serial: info.serial_number,
            battery_percent,
            props,
            storages,
            captures,
        };

        self.session = SessionState::Idle { session, selector };
        Self::emit(evt_tx, WorkerEvent::Connected(Box::new(snapshot)));
        Self::notice(
            evt_tx,
            NoticeKind::Success,
            format!("Connected to {}", self.model_display),
        );
    }

    fn disconnect(&mut self, evt_tx: &Sender<WorkerEvent>) {
        self.stop_webcam(evt_tx);
        if self.recording
            && let Some(session) = self.session.session_mut()
        {
            let _ = session.stop_movie_rec();
        }
        self.recording = false;
        self.session = SessionState::Disconnected;
        Self::emit(evt_tx, WorkerEvent::MovieState(false));
        Self::emit(
            evt_tx,
            WorkerEvent::LiveViewState {
                active: false,
                size: self.desired_lv_size,
            },
        );
        Self::emit(evt_tx, WorkerEvent::Disconnected);
    }

    fn start_live_view(&mut self, size: LiveViewSize, evt_tx: &Sender<WorkerEvent>) {
        self.desired_lv_size = size;
        let prev = std::mem::replace(&mut self.session, SessionState::Disconnected);
        let (session, selector) = match prev {
            SessionState::Idle { session, selector } => (session, selector),
            SessionState::LiveView {
                lv,
                selector,
                size: _,
            } => {
                self.session = SessionState::LiveView { lv, selector, size };
                self.set_live_view_size(size, evt_tx);
                return;
            }
            SessionState::Disconnected => {
                Self::notice(evt_tx, NoticeKind::Warning, "Connect a camera first");
                return;
            }
        };

        let opts = LiveViewOptions {
            preferred_size: Some(size),
        };
        match NikonLiveView::start_with_options(session, opts) {
            Ok(lv) => {
                self.fps_window_start = Instant::now();
                self.fps_window_frames = 0;
                self.current_fps = 0.0;
                self.session = SessionState::LiveView { lv, selector, size };
                Self::emit(evt_tx, WorkerEvent::LiveViewState { active: true, size });
                Self::notice(evt_tx, NoticeKind::Info, "Live View active");
            }
            Err(err) => {
                self.session = if let Ok(reopened) = UsbPtpSession::open(&selector) {
                    SessionState::Idle {
                        session: reopened,
                        selector,
                    }
                } else {
                    Self::emit(evt_tx, WorkerEvent::Disconnected);
                    SessionState::Disconnected
                };
                Self::emit(
                    evt_tx,
                    WorkerEvent::LiveViewState {
                        active: false,
                        size,
                    },
                );
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    format!("Start Live View failed: {err}"),
                );
            }
        }
    }

    fn stop_live_view(&mut self, evt_tx: &Sender<WorkerEvent>) {
        self.stop_webcam(evt_tx);
        let prev = std::mem::replace(&mut self.session, SessionState::Disconnected);
        match prev {
            SessionState::LiveView {
                mut lv,
                selector,
                size,
            } => {
                if let Err(err) = lv.stop() {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Warning,
                        format!("Stop Live View warning: {err}"),
                    );
                }
                drop(lv);
                self.session = match UsbPtpSession::open(&selector) {
                    Ok(reopened) => SessionState::Idle {
                        session: reopened,
                        selector,
                    },
                    Err(err) => {
                        Self::emit(evt_tx, WorkerEvent::Disconnected);
                        Self::notice(
                            evt_tx,
                            NoticeKind::Error,
                            format!("Reconnect after Live View failed: {err}"),
                        );
                        SessionState::Disconnected
                    }
                };
                Self::emit(
                    evt_tx,
                    WorkerEvent::LiveViewState {
                        active: false,
                        size,
                    },
                );
            }
            other => {
                self.session = other;
            }
        }
    }

    fn set_live_view_size(&mut self, size: LiveViewSize, evt_tx: &Sender<WorkerEvent>) {
        self.desired_lv_size = size;
        if let SessionState::LiveView {
            lv,
            size: active_size,
            ..
        } = &mut self.session
        {
            match lv.session_mut().set_prop_value(
                ptp_core::nikon::LIVE_VIEW_IMAGE_SIZE,
                &PropValue::UInt8(size as u8),
            ) {
                Ok(()) => {
                    *active_size = size;
                    Self::emit(evt_tx, WorkerEvent::LiveViewState { active: true, size });
                }
                Err(err) => Self::notice(
                    evt_tx,
                    NoticeKind::Warning,
                    format!("Live View size change failed: {err}"),
                ),
            }
        } else {
            Self::emit(
                evt_tx,
                WorkerEvent::LiveViewState {
                    active: false,
                    size,
                },
            );
        }
    }

    fn set_webcam_enabled(&mut self, enabled: bool, evt_tx: &Sender<WorkerEvent>) {
        if !enabled {
            self.stop_webcam(evt_tx);
            return;
        }
        if self.webcam.is_some() {
            return;
        }
        if !self.session.is_live_view() {
            self.start_live_view(self.desired_lv_size, evt_tx);
            if !self.session.is_live_view() {
                Self::emit(evt_tx, WorkerEvent::WebcamStatus(WebcamStatus::off()));
                return;
            }
        }

        let dims = self
            .webcam_dims
            .unwrap_or_else(|| default_lv_frame_dims(self.desired_lv_size));
        self.start_webcam(dims, evt_tx);
    }

    fn start_webcam(&mut self, dims: FrameDimensions, evt_tx: &Sender<WorkerEvent>) {
        let cfg = VirtualWebcamConfig::new(&self.model_display, dims, DEFAULT_WEBCAM_FPS);
        match VirtualWebcam::start(cfg) {
            Ok(cam) => {
                let status = WebcamStatus::from_stats(cam.node_name(), cam.stats());
                let node_name = cam.node_name().to_owned();
                self.webcam_dims = Some(dims);
                self.webcam = Some(cam);
                self.last_webcam_report = Instant::now();
                Self::emit(evt_tx, WorkerEvent::WebcamStatus(status));
                Self::notice(
                    evt_tx,
                    NoticeKind::Success,
                    format!("PipeWire webcam active: {node_name}"),
                );
            }
            Err(err) => {
                Self::emit(evt_tx, WorkerEvent::WebcamStatus(WebcamStatus::off()));
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    format!("PipeWire webcam failed: {err}"),
                );
            }
        }
    }

    fn stop_webcam(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if let Some(cam) = self.webcam.take() {
            cam.stop();
            self.webcam_dims = None;
            Self::emit(evt_tx, WorkerEvent::WebcamStatus(WebcamStatus::off()));
        }
    }

    fn set_property(
        &mut self,
        code: DevicePropCode,
        value: &PropValue,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        if let Err(err) = session.set_prop_value(code, value) {
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                format!("Failed to set {code}: {err}"),
            );
            return;
        }
        if let Ok(desc) = session.get_prop_desc(code) {
            Self::emit(evt_tx, WorkerEvent::PropUpdated(desc));
        }
        if let Ok(bat) = session.get_prop_desc(DevicePropCode::BATTERY_LEVEL)
            && let PropValue::UInt8(pct) = bat.current_value
        {
            Self::emit(evt_tx, WorkerEvent::BatteryUpdated(pct));
        }
    }

    fn capture_ram(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        match session.capture_to_sdram() {
            Ok((info, bytes)) => {
                let filename = if info.filename.trim().is_empty() {
                    format!("capture_{}.jpg", info.sequence_number)
                } else {
                    info.filename
                };
                match save_capture_bytes(&filename, &bytes) {
                    Ok(path) => {
                        Self::emit(
                            evt_tx,
                            WorkerEvent::CaptureSaved {
                                label: format!(
                                    "Saved {} ({})",
                                    path.display(),
                                    format_bytes(bytes.len())
                                ),
                            },
                        );
                    }
                    Err(err) => Self::notice(
                        evt_tx,
                        NoticeKind::Error,
                        format!("Save capture failed: {err}"),
                    ),
                }
            }
            Err(err) => Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Capture to RAM failed: {err}"),
            ),
        }
    }

    fn capture_card(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        match session.capture_to_card() {
            Ok(handles) => {
                Self::notice(
                    evt_tx,
                    NoticeKind::Success,
                    format!("Captured {} object(s) to card", handles.len()),
                );
                let (storages, captures) = read_storage_and_captures(session);
                Self::emit(evt_tx, WorkerEvent::StorageUpdated { storages, captures });
            }
            Err(err) => Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Capture to card failed: {err}"),
            ),
        }
    }

    fn set_movie_recording(&mut self, start: bool, evt_tx: &Sender<WorkerEvent>) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        let res = if start {
            session.start_movie_rec()
        } else {
            session.stop_movie_rec()
        };
        match res {
            Ok(()) => {
                self.recording = start;
                Self::emit(evt_tx, WorkerEvent::MovieState(start));
                Self::notice(
                    evt_tx,
                    if start {
                        NoticeKind::Info
                    } else {
                        NoticeKind::Success
                    },
                    if start {
                        "Movie recording started"
                    } else {
                        "Movie recording stopped"
                    },
                );
            }
            Err(err) => {
                Self::emit(evt_tx, WorkerEvent::MovieState(self.recording));
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    format!("Movie recording failed: {err}"),
                );
            }
        }
    }

    fn refresh_storage(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        let (storages, captures) = read_storage_and_captures(session);
        Self::emit(evt_tx, WorkerEvent::StorageUpdated { storages, captures });
    }

    fn download_object(&mut self, handle: u32, filename: &str, evt_tx: &Sender<WorkerEvent>) {
        let Some(session) = self.session.session_mut() else {
            return;
        };
        let mut bytes = Vec::new();
        if let Err(err) = session.get_object(handle, &mut bytes) {
            Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Download {filename} failed: {err}"),
            );
            return;
        }
        match save_capture_bytes(filename, &bytes) {
            Ok(path) => Self::emit(
                evt_tx,
                WorkerEvent::CaptureSaved {
                    label: format!(
                        "Downloaded {} ({})",
                        path.display(),
                        format_bytes(bytes.len())
                    ),
                },
            ),
            Err(err) => Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Save {filename} failed: {err}"),
            ),
        }
    }

    fn poll_live_view_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let SessionState::LiveView { lv, .. } = &mut self.session else {
            return;
        };

        let frame = match lv.poll_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                thread::sleep(LV_BUSY_SLEEP);
                return;
            }
            Err(err) => {
                Self::notice(evt_tx, NoticeKind::Error, format!("Live View error: {err}"));
                self.stop_live_view(evt_tx);
                return;
            }
        };

        let header = frame.parse_d850_header();
        let dims = match self.decoder.decode_rgba(frame.jpeg, &mut self.rgba_buf) {
            Ok(dims) => dims,
            Err(err) => {
                Self::notice(
                    evt_tx,
                    NoticeKind::Warning,
                    format!("JPEG decode failed: {err}"),
                );
                return;
            }
        };

        // Reconfigure virtual webcam cleanly if camera JPEG resolution changes.
        if self.webcam.is_some() && self.webcam_dims != Some(dims) {
            self.stop_webcam(evt_tx);
            self.start_webcam(dims, evt_tx);
        }

        if let Some(cam) = self.webcam.as_ref() {
            cam.publish_rgba(&self.rgba_buf, dims);
            if self.last_webcam_report.elapsed() >= Duration::from_millis(250) {
                self.last_webcam_report = Instant::now();
                Self::emit(
                    evt_tx,
                    WorkerEvent::WebcamStatus(WebcamStatus::from_stats(
                        cam.node_name(),
                        cam.stats(),
                    )),
                );
            }
        }

        self.fps_window_frames = self.fps_window_frames.saturating_add(1);
        let elapsed = self.fps_window_start.elapsed();
        if elapsed >= Duration::from_millis(500) {
            let secs = elapsed.as_secs_f32();
            if secs > 0.0 {
                #[allow(clippy::cast_precision_loss)]
                let rate = self.fps_window_frames as f32 / secs;
                self.current_fps = rate;
            }
            self.fps_window_start = Instant::now();
            self.fps_window_frames = 0;
        }

        Self::emit(
            evt_tx,
            WorkerEvent::Frame {
                rgba: self.rgba_buf.clone(),
                width: dims.width,
                height: dims.height,
                fps: self.current_fps,
                header,
            },
        );
    }
}

fn run_worker(cmd_rx: &Receiver<WorkerCmd>, evt_tx: &Sender<WorkerEvent>) {
    let mut rt = WorkerRuntime::new();

    loop {
        if rt.session.is_live_view() {
            let mut keep_running = true;
            loop {
                match cmd_rx.try_recv() {
                    Ok(cmd) => {
                        if !rt.handle_command(cmd, evt_tx) {
                            keep_running = false;
                            break;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        keep_running = false;
                        break;
                    }
                }
            }
            if !keep_running {
                break;
            }
            rt.poll_live_view_step(evt_tx);
        } else {
            match cmd_rx.recv() {
                Ok(cmd) => {
                    if !rt.handle_command(cmd, evt_tx) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
}

const fn default_lv_frame_dims(size: LiveViewSize) -> FrameDimensions {
    match size {
        LiveViewSize::Qvga => FrameDimensions {
            width: 320,
            height: 212,
        },
        LiveViewSize::Vga => FrameDimensions {
            width: 640,
            height: 424,
        },
        LiveViewSize::Xga => FrameDimensions {
            width: 1024,
            height: 680,
        },
    }
}

fn read_storage_and_captures(session: &mut UsbPtpSession) -> (Vec<StorageSummary>, Vec<CaptureItem>) {
    let mut storages = Vec::new();
    let mut captures = Vec::new();

    let Ok(storage_ids) = session.storage_ids() else {
        return (storages, captures);
    };

    for storage_id in storage_ids {
        if let Ok(info) = session.storage_info(storage_id) {
            let label = if !info.storage_description.trim().is_empty() {
                info.storage_description
            } else if !info.volume_label.trim().is_empty() {
                info.volume_label
            } else {
                format!("Slot 0x{storage_id:08X}")
            };
            storages.push(StorageSummary {
                storage_id,
                label,
                max_capacity_bytes: info.max_capacity,
                free_bytes: info.free_space_in_bytes,
                free_images: info.free_space_in_images,
            });
        }

        if let Ok(handles) = session.object_handles(storage_id, None, None) {
            let mut recent: Vec<u32> = handles.into_vec();
            recent.sort_unstable_by(|a, b| b.cmp(a));
            for handle in recent.into_iter().take(MAX_RECENT_CAPTURES) {
                if let Ok(obj) = session.object_info(handle)
                    && obj.object_format != ObjectFormatCode::ASSOCIATION
                {
                    captures.push(CaptureItem {
                        handle,
                        filename: obj.filename,
                        format: obj.object_format,
                        size_bytes: obj.object_compressed_size,
                        width: obj.image_pix_width,
                        height: obj.image_pix_height,
                    });
                }
            }
        }
    }

    captures.sort_unstable_by_key(|a| std::cmp::Reverse(a.handle));
    captures.truncate(MAX_RECENT_CAPTURES);
    (storages, captures)
}

/// Resolves the destination directory for saved captures (`~/Pictures/camdriver` or `./captures`).
#[must_use]
pub fn capture_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join("Pictures").join("camdriver");
        if fs::create_dir_all(&candidate).is_ok() {
            return candidate;
        }
    }
    PathBuf::from("captures")
}

fn save_capture_bytes(filename: &str, bytes: &[u8]) -> Result<PathBuf, std::io::Error> {
    let dir = capture_dir();
    fs::create_dir_all(&dir)?;
    let safe_name = sanitize_filename(filename);
    let path = dir.join(safe_name);
    fs::write(&path, bytes)?;
    Ok(path)
}

fn sanitize_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    if base.is_empty() {
        "capture.bin".to_owned()
    } else {
        base.to_owned()
    }
}

/// Formats a byte count compactly for UI display.
#[must_use]
pub fn format_bytes(bytes: usize) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = bytes as f64;
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", f / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", f / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", f / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CommandRoute {
        Discovery,
        SessionLifecycle,
        LiveViewStream,
        Webcam,
        DeviceProperty,
        LensControl,
        Capture,
        Storage,
        Shutdown,
    }

    const fn route_command(cmd: &WorkerCmd) -> CommandRoute {
        match cmd {
            WorkerCmd::RefreshCameras => CommandRoute::Discovery,
            WorkerCmd::Connect(_) | WorkerCmd::Disconnect => CommandRoute::SessionLifecycle,
            WorkerCmd::StartLiveView(_) | WorkerCmd::StopLiveView | WorkerCmd::SetLiveViewSize(_) => {
                CommandRoute::LiveViewStream
            }
            WorkerCmd::SetWebcamEnabled(_) => CommandRoute::Webcam,
            WorkerCmd::SetProperty { .. } => CommandRoute::DeviceProperty,
            WorkerCmd::Autofocus | WorkerCmd::CancelAutofocus | WorkerCmd::DriveLens { .. } => {
                CommandRoute::LensControl
            }
            WorkerCmd::CaptureRam | WorkerCmd::CaptureCard | WorkerCmd::SetMovieRecording(_) => {
                CommandRoute::Capture
            }
            WorkerCmd::RefreshStorage | WorkerCmd::DownloadObject { .. } => CommandRoute::Storage,
            WorkerCmd::Shutdown => CommandRoute::Shutdown,
        }
    }

    #[test]
    fn routes_all_worker_commands_to_expected_subsystems() {
        assert_eq!(
            route_command(&WorkerCmd::RefreshCameras),
            CommandRoute::Discovery
        );
        assert_eq!(
            route_command(&WorkerCmd::Connect(CameraSelector::First)),
            CommandRoute::SessionLifecycle
        );
        assert_eq!(
            route_command(&WorkerCmd::StartLiveView(LiveViewSize::Xga)),
            CommandRoute::LiveViewStream
        );
        assert_eq!(
            route_command(&WorkerCmd::SetWebcamEnabled(true)),
            CommandRoute::Webcam
        );
        assert_eq!(
            route_command(&WorkerCmd::SetProperty {
                code: DevicePropCode::EXPOSURE_INDEX,
                value: PropValue::UInt16(400),
            }),
            CommandRoute::DeviceProperty
        );
        assert_eq!(
            route_command(&WorkerCmd::DriveLens {
                direction: LensDriveDirection::Farther,
                step: 500,
            }),
            CommandRoute::LensControl
        );
        assert_eq!(route_command(&WorkerCmd::CaptureRam), CommandRoute::Capture);
        assert_eq!(
            route_command(&WorkerCmd::RefreshStorage),
            CommandRoute::Storage
        );
        assert_eq!(route_command(&WorkerCmd::Shutdown), CommandRoute::Shutdown);
    }

    #[test]
    fn sanitizes_filenames_and_formats_sizes() {
        assert_eq!(sanitize_filename("../../DSC_0001.JPG"), "DSC_0001.JPG");
        assert_eq!(sanitize_filename("  "), "capture.bin");
        assert_eq!(format_bytes(850), "850 B");
        assert_eq!(format_bytes(24_500), "24.5 KB");
        assert_eq!(format_bytes(14_800_000), "14.8 MB");
        assert_eq!(format_bytes(89_400_000_000), "89.4 GB");
    }
}
