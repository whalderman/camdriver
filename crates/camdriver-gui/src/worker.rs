//! Non-blocking background worker owning USB PTP session, JPEG decode, and `PipeWire` webcam.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use camdriver_frame::{
    ContinuousAfController, FocusRoi, FrameDecoder, FrameDimensions, LuminanceHistogram,
    PixelFormat, PreviewOverlayConfig, SlateKind, StreamTrim, StreamTrimLut,
    apply_preview_overlays_in_place, crop_scale_rgba, measure_rgba_focus,
    render_standby_slate_rgba, rgba_to_format, sample_wb_warmth_trim,
};
use camdriver_pipewire::{VirtualWebcam, VirtualWebcamConfig, VirtualWebcamStats};
use camdriver_usb::{
    CameraDescriptor, CameraSelector, LiveViewOptions, NikonLiveView, UsbError, UsbPtpSession,
    select_af_f_value,
};
#[cfg(unix)]
use camdriver_v4l2::DaemonIpcClient;
use camdriver_v4l2::{V4l2LoopbackSink, V4l2OutputSize};
use ptp_core::{
    DataTypeCode, DevicePropCode, DevicePropDesc, EventCode, LensDriveDirection,
    LiveViewHeaderInfo, LiveViewSize, ObjectFormatCode, PropValue, PtpError, ResponseCode, nikon,
};

use crate::png;
use crate::sequence::{CaptureTarget as SeqCaptureTarget, SequenceAction, SequenceProgress, SequenceRunner, SequenceSpec};

/// Ordered list of exposure, color, and Live View AF properties surfaced in the inspector.
pub const INSPECTOR_PROPS: [DevicePropCode; 17] = [
    DevicePropCode::EXPOSURE_INDEX,
    DevicePropCode::EXPOSURE_TIME,
    DevicePropCode::F_NUMBER,
    DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
    DevicePropCode::EXPOSURE_PROGRAM_MODE,
    DevicePropCode::WHITE_BALANCE,
    DevicePropCode::EXPOSURE_METERING_MODE,
    DevicePropCode::FOCUS_MODE,
    nikon::LIVE_VIEW_AF_FOCUS,
    nikon::LIVE_VIEW_AF_AREA,
    nikon::ISO_AUTO,
    nikon::WB_COLOR_TEMP,
    nikon::ACTIVE_PIC_CTRL_ITEM,
    nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO,
    nikon::LIVE_VIEW_PROHIBIT_CONDITION,
    nikon::LIVE_VIEW_SELECTOR,
    nikon::START_MOVIE_REC_PROHIBIT_CONDITION,
];

const MAX_RECENT_CAPTURES: usize = 24;
const DEFAULT_WEBCAM_FPS: u32 = 30;
const V4L2_DIMS: FrameDimensions = V4l2OutputSize::Hd720p.dimensions();
const DAEMON_CLAIM_TIMEOUT: Duration = Duration::from_millis(500);
const DEFAULT_DAEMON_V4L2_LABEL: &str = "/dev/video0";
const LV_BUSY_SLEEP: Duration = Duration::from_millis(4);
const LV_TARGET_INTERVAL: Duration = Duration::from_millis(33);
const AF_POLL_INTERVAL: Duration = Duration::from_millis(60);
const AF_TIMEOUT: Duration = Duration::from_secs(5);
const NIKON_EVENT_POLL_INTERVAL: Duration = Duration::from_millis(250);
const FOCUS_JOG_INTERVAL: Duration = Duration::from_millis(90);
const RECONNECT_INTERVAL: Duration = Duration::from_millis(1500);
const IDLE_TICK_INTERVAL: Duration = Duration::from_millis(250);
const CAF_MEASURE_EVERY_FRAMES: u32 = 3;

/// Virtual webcam frame routing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebcamOutputMode {
    #[default]
    Live,
    Frozen,
    Privacy,
}

/// Auto-recovery preferences shared between GUI state and worker loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResilienceFlags {
    pub keep_lv_awake: bool,
    pub auto_reconnect: bool,
}

impl Default for ResilienceFlags {
    fn default() -> Self {
        Self {
            keep_lv_awake: true,
            auto_reconnect: true,
        }
    }
}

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

/// Latest decoded Live View RGBA frame handed to the UI via a zero-backlog mailbox.
#[derive(Debug)]
pub struct GuiFramePayload {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub header: Option<LiveViewHeaderInfo>,
    pub histogram: Option<LuminanceHistogram>,
}

#[derive(Debug, Default)]
struct LatestGuiFrame {
    slot: Mutex<Option<GuiFramePayload>>,
}

impl LatestGuiFrame {
    fn publish(
        &self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        fps: f32,
        header: Option<LiveViewHeaderInfo>,
        histogram: Option<LuminanceHistogram>,
    ) {
        if let Ok(mut guard) = self.slot.lock() {
            *guard = Some(GuiFramePayload {
                rgba,
                width,
                height,
                fps,
                header,
                histogram,
            });
        }
    }

    fn take(&self) -> Option<GuiFramePayload> {
        self.slot.lock().ok().and_then(|mut guard| guard.take())
    }

    fn clear(&self) {
        if let Ok(mut guard) = self.slot.lock() {
            *guard = None;
        }
    }
}

/// Commands dispatched from the GUI thread to the background camera worker.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerCmd {
    /// Discover connected cameras, connect to the first, and auto-start Live View.
    Bootstrap,
    RefreshCameras,
    Connect(CameraSelector),
    Disconnect,
    StartLiveView(LiveViewSize),
    StopLiveView,
    SetLiveViewSize(LiveViewSize),
    SetWebcamEnabled(bool),
    SetWebcamOutputMode(WebcamOutputMode),
    SetAutoStartWebcam(bool),
    SetProperty {
        code: DevicePropCode,
        value: PropValue,
    },
    Autofocus,
    CancelAutofocus,
    SetContinuousAf(bool),
    ClickToFocus {
        u: f32,
        v: f32,
        mirrored: bool,
        trigger_af: bool,
    },
    SetLiveViewZoom(u8),
    SetFocusJog(f32),
    DriveLens {
        direction: LensDriveDirection,
        step: u16,
    },
    TakeSnapshot,
    CaptureRam,
    CaptureCard,
    SetMovieRecording(bool),
    SetStreamTrim(StreamTrim),
    SampleWbEyedropper {
        u: f32,
        v: f32,
        mirrored: bool,
    },
    SetPreviewOverlays(PreviewOverlayConfig),
    SetGhostFrame(Option<Arc<[u8]>>),
    SetResilience(ResilienceFlags),
    StartSequence(SequenceSpec),
    CancelSequence,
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
    Reconnecting(bool),
    LiveViewState {
        active: bool,
        size: LiveViewSize,
    },
    WebcamStatus(WebcamStatus),
    WebcamOutputModeChanged(WebcamOutputMode),
    PropUpdated(DevicePropDesc),
    BatteryUpdated(u8),
    AutofocusActive(bool),
    ContinuousAfState(bool),
    StorageUpdated {
        storages: Vec<StorageSummary>,
        captures: Vec<CaptureItem>,
    },
    LocalSaveAdded {
        path: PathBuf,
        filename: String,
        rgba: Arc<[u8]>,
        width: u32,
        height: u32,
    },
    CaptureSaved {
        label: String,
    },
    TrimUpdated(StreamTrim),
    SequenceProgress(Option<SequenceProgress>),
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
    latest_frame: Arc<LatestGuiFrame>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    /// Spawns the background camera worker thread with initial startup/resilience preferences.
    pub fn spawn(
        auto_start_webcam: bool,
        initial_trim: StreamTrim,
        initial_overlays: PreviewOverlayConfig,
        resilience: ResilienceFlags,
    ) -> Result<Self, std::io::Error> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let latest_frame = Arc::new(LatestGuiFrame::default());
        let worker_frame = Arc::clone(&latest_frame);
        let join = thread::Builder::new()
            .name("camdriver-gui-worker".to_owned())
            .spawn(move || {
                run_worker(
                    &cmd_rx,
                    &evt_tx,
                    &worker_frame,
                    auto_start_webcam,
                    initial_trim,
                    initial_overlays,
                    resilience,
                );
            })?;
        Ok(Self {
            cmd_tx,
            evt_rx,
            latest_frame,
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

    /// Takes the most recently decoded Live View frame, dropping older unseen frames.
    #[must_use]
    pub fn take_latest_frame(&self) -> Option<GuiFramePayload> {
        self.latest_frame.take()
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
    Reconnecting {
        selector: CameraSelector,
    },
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
            Self::Disconnected | Self::Reconnecting { .. } => None,
            Self::Idle { session, .. } => Some(session),
            Self::LiveView { lv, .. } => Some(lv.session_mut()),
        }
    }

    fn selector(&self) -> Option<CameraSelector> {
        match self {
            Self::Disconnected => None,
            Self::Reconnecting { selector }
            | Self::Idle { selector, .. }
            | Self::LiveView { selector, .. } => Some(selector.clone()),
        }
    }

    fn is_live_view(&self) -> bool {
        matches!(self, Self::LiveView { .. })
    }

    fn is_reconnecting(&self) -> bool {
        matches!(self, Self::Reconnecting { .. })
    }
}

struct WorkerRuntime<'a> {
    session: SessionState,
    model_display: String,
    desired_lv_size: LiveViewSize,
    auto_start_webcam: bool,
    resilience: ResilienceFlags,
    decoder: FrameDecoder,
    clean_rgba_buf: Vec<u8>,
    clean_dims: Option<FrameDimensions>,
    preview_rgba_buf: Vec<u8>,
    last_header: Option<LiveViewHeaderInfo>,
    histogram_frame_counter: u32,
    trim: StreamTrim,
    trim_lut: StreamTrimLut,
    preview_overlays: PreviewOverlayConfig,
    ghost_frame: Option<Arc<[u8]>>,
    webcam: Option<VirtualWebcam>,
    webcam_dims: Option<FrameDimensions>,
    webcam_mode: WebcamOutputMode,
    #[cfg(unix)]
    daemon_ipc: Option<DaemonIpcClient>,
    v4l2_direct: Option<V4l2LoopbackSink>,
    v4l2_label: Option<String>,
    v4l2_scaled_rgba: Vec<u8>,
    v4l2_i420_buf: Vec<u8>,
    v4l2_slate_i420: Option<(SlateKind, Vec<u8>)>,
    privacy_slate_buf: Vec<u8>,
    privacy_slate_dims: Option<FrameDimensions>,
    reconnect_slate_buf: Vec<u8>,
    reconnect_slate_dims: Option<FrameDimensions>,
    latest_frame: &'a LatestGuiFrame,
    prop_cache: HashMap<DevicePropCode, DevicePropDesc>,
    fps_window_start: Instant,
    fps_window_frames: u32,
    current_fps: f32,
    last_frame_at: Instant,
    last_webcam_report: Instant,
    last_event_poll: Instant,
    last_reconnect_probe: Instant,
    recording: bool,
    af_in_flight: Option<Instant>,
    last_af_poll: Instant,
    continuous_af_enabled: bool,
    continuous_af: ContinuousAfController,
    caf_frame_counter: u32,
    focus_jog: f32,
    last_focus_jog_at: Instant,
    sequence: SequenceRunner,
    snapshot_seq: u32,
}

impl<'a> WorkerRuntime<'a> {
    fn new(
        latest_frame: &'a LatestGuiFrame,
        auto_start_webcam: bool,
        initial_trim: StreamTrim,
        initial_overlays: PreviewOverlayConfig,
        resilience: ResilienceFlags,
    ) -> Self {
        let now = Instant::now();
        Self {
            session: SessionState::Disconnected,
            model_display: "PTP Camera".to_owned(),
            desired_lv_size: LiveViewSize::Xga,
            auto_start_webcam,
            resilience,
            decoder: FrameDecoder::default(),
            clean_rgba_buf: Vec::new(),
            clean_dims: None,
            preview_rgba_buf: Vec::new(),
            last_header: None,
            histogram_frame_counter: 0,
            trim: initial_trim,
            trim_lut: StreamTrimLut::from_trim(initial_trim),
            preview_overlays: initial_overlays,
            ghost_frame: None,
            webcam: None,
            webcam_dims: None,
            webcam_mode: WebcamOutputMode::Live,
            #[cfg(unix)]
            daemon_ipc: None,
            v4l2_direct: None,
            v4l2_label: None,
            v4l2_scaled_rgba: Vec::new(),
            v4l2_i420_buf: Vec::new(),
            v4l2_slate_i420: None,
            privacy_slate_buf: Vec::new(),
            privacy_slate_dims: None,
            reconnect_slate_buf: Vec::new(),
            reconnect_slate_dims: None,
            latest_frame,
            prop_cache: HashMap::new(),
            fps_window_start: now,
            fps_window_frames: 0,
            current_fps: 0.0,
            last_frame_at: now,
            last_webcam_report: now,
            last_event_poll: now,
            last_reconnect_probe: now,
            recording: false,
            af_in_flight: None,
            last_af_poll: now,
            continuous_af_enabled: false,
            continuous_af: ContinuousAfController::new(),
            caf_frame_counter: 0,
            focus_jog: 0.0,
            last_focus_jog_at: now,
            sequence: SequenceRunner::new(),
            snapshot_seq: 0,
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
            WorkerCmd::Bootstrap => {
                self.bootstrap(evt_tx);
                true
            }
            WorkerCmd::RefreshCameras => {
                match camdriver_usb::list_cameras() {
                    Ok(cameras) => Self::emit(evt_tx, WorkerEvent::Cameras(cameras)),
                    Err(err) => Self::notice(evt_tx, NoticeKind::Error, err.to_string()),
                }
                true
            }
            WorkerCmd::Connect(selector) => {
                self.connect(selector, true, evt_tx);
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
            WorkerCmd::SetWebcamOutputMode(mode) => {
                self.set_webcam_output_mode(mode, evt_tx);
                true
            }
            WorkerCmd::SetAutoStartWebcam(enabled) => {
                self.auto_start_webcam = enabled;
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

    fn bootstrap(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let cameras = match camdriver_usb::list_cameras() {
            Ok(cameras) => cameras,
            Err(err) => {
                Self::notice(evt_tx, NoticeKind::Error, err.to_string());
                return;
            }
        };
        let has_camera = !cameras.is_empty();
        Self::emit(evt_tx, WorkerEvent::Cameras(cameras));
        if has_camera {
            self.connect(CameraSelector::First, true, evt_tx);
        }
    }

    fn handle_device_command(&mut self, cmd: WorkerCmd, evt_tx: &Sender<WorkerEvent>) {
        match cmd {
            WorkerCmd::SetProperty { code, value } => self.set_property(code, &value, evt_tx),
            WorkerCmd::Autofocus => self.run_autofocus(evt_tx),
            WorkerCmd::CancelAutofocus => self.cancel_autofocus(evt_tx),
            WorkerCmd::SetContinuousAf(enabled) => self.set_continuous_af(enabled, evt_tx),
            WorkerCmd::ClickToFocus {
                u,
                v,
                mirrored,
                trigger_af,
            } => self.click_to_focus(u, v, mirrored, trigger_af, evt_tx),
            WorkerCmd::SetLiveViewZoom(step) => self.set_live_view_zoom(step, evt_tx),
            WorkerCmd::SetFocusJog(velocity) => self.set_focus_jog(velocity, evt_tx),
            WorkerCmd::DriveLens { direction, step } => {
                if let Some(session) = self.session.session_mut()
                    && let Err(err) = session.drive_lens(direction, step)
                {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Warning,
                        format!("Lens drive failed: {err}"),
                    );
                }
            }
            WorkerCmd::TakeSnapshot => self.take_snapshot(evt_tx),
            WorkerCmd::CaptureRam => self.capture_ram(evt_tx),
            WorkerCmd::CaptureCard => self.capture_card(evt_tx),
            WorkerCmd::SetMovieRecording(start) => self.set_movie_recording(start, evt_tx),
            WorkerCmd::SetStreamTrim(trim) => {
                self.trim = StreamTrim::new(trim.brightness, trim.contrast, trim.warmth);
                self.trim_lut = StreamTrimLut::from_trim(self.trim);
            }
            WorkerCmd::SampleWbEyedropper { u, v, mirrored } => {
                self.sample_wb_eyedropper(u, v, mirrored, evt_tx);
            }
            WorkerCmd::SetPreviewOverlays(cfg) => {
                self.preview_overlays = cfg;
            }
            WorkerCmd::SetGhostFrame(ghost) => {
                self.ghost_frame = ghost;
            }
            WorkerCmd::SetResilience(flags) => {
                self.resilience = flags;
            }
            WorkerCmd::StartSequence(spec) => {
                self.sequence.start(spec, Instant::now());
                Self::emit(
                    evt_tx,
                    WorkerEvent::SequenceProgress(
                        self.sequence.is_active().then(|| self.sequence.progress()),
                    ),
                );
            }
            WorkerCmd::CancelSequence => {
                self.sequence.cancel();
                Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
                Self::notice(evt_tx, NoticeKind::Info, "Sequence cancelled");
            }
            WorkerCmd::RefreshStorage => self.refresh_storage(evt_tx),
            WorkerCmd::DownloadObject { handle, filename } => {
                self.download_object(handle, &filename, evt_tx);
            }
            _ => {}
        }
    }

    fn run_autofocus(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if self.session.is_live_view() {
            if self.af_in_flight.is_some() {
                return;
            }
            if let Some(session) = self.session.session_mut() {
                match session.start_autofocus() {
                    Ok(()) => {
                        let now = Instant::now();
                        self.af_in_flight = Some(now);
                        self.last_af_poll = now;
                        self.continuous_af.on_af_started(now);
                        Self::emit(evt_tx, WorkerEvent::AutofocusActive(true));
                    }
                    Err(err) => Self::notice(
                        evt_tx,
                        NoticeKind::Warning,
                        format!("Autofocus failed: {err}"),
                    ),
                }
            }
            return;
        }

        if let Some(session) = self.session.session_mut() {
            match session.autofocus() {
                Ok(()) => Self::notice(evt_tx, NoticeKind::Success, "Autofocus locked"),
                Err(err) => Self::notice(
                    evt_tx,
                    NoticeKind::Warning,
                    format!("Autofocus failed: {err}"),
                ),
            }
        }
    }

    fn cancel_autofocus(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if let Some(session) = self.session.session_mut() {
            match session.cancel_autofocus() {
                Ok(()) => {
                    self.af_in_flight = None;
                    self.continuous_af.on_af_finished(Instant::now());
                    Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
                    Self::notice(evt_tx, NoticeKind::Info, "Autofocus cancelled");
                }
                Err(err) => Self::notice(
                    evt_tx,
                    NoticeKind::Warning,
                    format!("Cancel AF failed: {err}"),
                ),
            }
        }
    }

    fn set_continuous_af(&mut self, enabled: bool, evt_tx: &Sender<WorkerEvent>) {
        if !enabled {
            self.continuous_af_enabled = false;
            self.continuous_af.reset();
            if self.af_in_flight.is_some()
                && let Some(session) = self.session.session_mut()
            {
                let _ = session.cancel_autofocus();
                self.af_in_flight = None;
                Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
            }
            let _ = self.apply_prop_smart(nikon::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(0), evt_tx);
            Self::emit(evt_tx, WorkerEvent::ContinuousAfState(false));
            Self::notice(evt_tx, NoticeKind::Info, "Continuous AF off (AF-S)");
            return;
        }

        let target_val = if let Some(session) = self.session.session_mut()
            && let Ok(desc) = session.get_prop_desc(nikon::LIVE_VIEW_AF_FOCUS)
        {
            select_af_f_value(&desc)
        } else {
            PropValue::UInt8(2)
        };

        if let Err(err) = self.apply_prop_smart(nikon::LIVE_VIEW_AF_FOCUS, &target_val, evt_tx) {
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                format!("Could not set camera AF-F mode ({err}); using host AF polling"),
            );
        }

        self.continuous_af_enabled = true;
        self.continuous_af.reset();
        self.caf_frame_counter = 0;
        Self::emit(evt_tx, WorkerEvent::ContinuousAfState(true));
        Self::notice(
            evt_tx,
            NoticeKind::Success,
            "Continuous AF active (AF-F + refocus watchdog)",
        );
        if self.session.is_live_view() {
            self.run_autofocus(evt_tx);
        }
    }

    fn apply_prop_smart(
        &mut self,
        code: DevicePropCode,
        value: &PropValue,
        evt_tx: &Sender<WorkerEvent>,
    ) -> Result<(), UsbError> {
        let cached = self.prop_cache.get(&code).cloned();
        let desc = if let Some(d) = cached {
            d
        } else {
            let fetched = match self.session.session_mut() {
                Some(session) => session.get_prop_desc(code)?,
                None => return Err(UsbError::NoCameraFound),
            };
            self.prop_cache.insert(code, fetched.clone());
            fetched
        };
        match &mut self.session {
            SessionState::Disconnected | SessionState::Reconnecting { .. } => {
                return Err(UsbError::NoCameraFound);
            }
            SessionState::Idle { session, .. } => {
                let _ = session.set_prop_validated(&desc, value)?;
            }
            SessionState::LiveView { lv, .. } => {
                let _ = lv.set_live_view_prop_validated(&desc, value)?;
            }
        }
        self.sync_prop_desc(code, evt_tx);
        Ok(())
    }

    fn sync_prop_desc(&mut self, code: DevicePropCode, evt_tx: &Sender<WorkerEvent>) {
        if let Some(session) = self.session.session_mut()
            && let Ok(desc) = session.get_prop_desc(code)
        {
            self.prop_cache.insert(code, desc.clone());
            Self::emit(evt_tx, WorkerEvent::PropUpdated(desc));
        }
    }

    fn click_to_focus(
        &mut self,
        u: f32,
        v: f32,
        mirrored: bool,
        trigger_af: bool,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        let header = self.last_header.unwrap_or_else(fallback_sensor_header);
        let (x, y) = header.normalized_to_sensor(u, v, mirrored);
        let res = match &mut self.session {
            SessionState::Disconnected | SessionState::Reconnecting { .. } => return,
            SessionState::Idle { session, .. } => session.click_to_focus(x, y, trigger_af),
            SessionState::LiveView { lv, .. } => lv.click_to_focus(x, y, trigger_af),
        };
        match res {
            Ok(updated_af_area) => {
                if let Some(desc) = updated_af_area {
                    self.prop_cache.insert(desc.code, desc.clone());
                    Self::emit(evt_tx, WorkerEvent::PropUpdated(desc));
                }
                if trigger_af {
                    let now = Instant::now();
                    self.af_in_flight = Some(now);
                    self.last_af_poll = now;
                    self.continuous_af.on_af_started(now);
                    Self::emit(evt_tx, WorkerEvent::AutofocusActive(true));
                }
            }
            Err(err) => Self::notice(
                evt_tx,
                NoticeKind::Warning,
                format!("Click-to-focus failed: {err}"),
            ),
        }
    }

    fn set_live_view_zoom(&mut self, step: u8, evt_tx: &Sender<WorkerEvent>) {
        let res = match &mut self.session {
            SessionState::Disconnected | SessionState::Reconnecting { .. } => return,
            SessionState::Idle { session, .. } => session.set_live_view_zoom(step),
            SessionState::LiveView { lv, .. } => lv.set_live_view_zoom(step),
        };
        match res {
            Ok(desc) => {
                self.prop_cache.insert(desc.code, desc.clone());
                Self::emit(evt_tx, WorkerEvent::PropUpdated(desc));
            }
            Err(err) => Self::notice(
                evt_tx,
                NoticeKind::Warning,
                format!("Live View zoom failed: {err}"),
            ),
        }
    }

    fn set_focus_jog(&mut self, velocity: f32, evt_tx: &Sender<WorkerEvent>) {
        if let Some((dir, step)) = focus_jog_step(velocity) {
            let was_idle = self.focus_jog.abs() < 0.03;
            self.focus_jog = velocity.clamp(-1.0, 1.0);
            if was_idle || self.last_focus_jog_at.elapsed() >= FOCUS_JOG_INTERVAL {
                self.drive_focus_jog(dir, step, evt_tx);
            }
        } else {
            self.focus_jog = 0.0;
        }
    }

    fn drive_focus_jog(
        &mut self,
        direction: LensDriveDirection,
        step: u16,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        self.last_focus_jog_at = Instant::now();
        if let Some(session) = self.session.session_mut()
            && let Err(err) = session.drive_lens(direction, step)
        {
            self.focus_jog = 0.0;
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                format!("Focus jog failed: {err}"),
            );
        }
    }

    fn poll_focus_jog_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some((dir, step)) = focus_jog_step(self.focus_jog) else {
            return;
        };
        if self.last_focus_jog_at.elapsed() >= FOCUS_JOG_INTERVAL {
            self.drive_focus_jog(dir, step, evt_tx);
        }
    }

    fn take_snapshot(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some(dims) = self.clean_dims else {
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                "No Live View frame available to snapshot",
            );
            return;
        };
        if self.clean_rgba_buf.is_empty() {
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                "No Live View frame available to snapshot",
            );
            return;
        }
        let encoded = match png::encode_rgba_png(dims.width, dims.height, &self.clean_rgba_buf) {
            Ok(bytes) => bytes,
            Err(err) => {
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    format!("Snapshot encode failed: {err}"),
                );
                return;
            }
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        let dir = capture_dir();
        if let Err(err) = fs::create_dir_all(&dir) {
            Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Snapshot directory failed: {err}"),
            );
            return;
        }
        let candidate = dir.join(format!("snapshot_{ts}.png"));
        let path = if candidate.exists() {
            dir.join(format!("snapshot_{ts}_{}.png", self.snapshot_seq))
        } else {
            candidate
        };
        let filename = path
            .file_name()
            .map_or_else(|| "snapshot.png".to_owned(), |n| n.to_string_lossy().into_owned());
        if let Err(err) = fs::write(&path, &encoded) {
            Self::notice(
                evt_tx,
                NoticeKind::Error,
                format!("Snapshot save failed: {err}"),
            );
            return;
        }
        copy_png_to_clipboard_async(encoded);
        let rgba_arc: Arc<[u8]> = Arc::from(self.clean_rgba_buf.clone());
        Self::emit(
            evt_tx,
            WorkerEvent::LocalSaveAdded {
                path: path.clone(),
                filename,
                rgba: rgba_arc,
                width: dims.width,
                height: dims.height,
            },
        );
        Self::notice(
            evt_tx,
            NoticeKind::Success,
            format!("Snapshot saved to {} (clipboard copy attempted)", path.display()),
        );
    }

    fn sample_wb_eyedropper(
        &mut self,
        u: f32,
        v: f32,
        mirrored: bool,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        let Some(dims) = self.clean_dims else {
            return;
        };
        let sample_u = if mirrored { 1.0 - u } else { u };
        if let Some(next_warmth) = sample_wb_warmth_trim(
            &self.clean_rgba_buf,
            dims.width,
            dims.height,
            sample_u,
            v,
            self.trim.warmth,
        ) {
            self.trim = StreamTrim::new(self.trim.brightness, self.trim.contrast, next_warmth);
            self.trim_lut = StreamTrimLut::from_trim(self.trim);
            Self::emit(evt_tx, WorkerEvent::TrimUpdated(self.trim));
            Self::notice(
                evt_tx,
                NoticeKind::Info,
                format!("WB eyedropper set Warmth trim to {next_warmth:+}"),
            );
        } else {
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                "Eyedropper area is clipped — click a mid-tone neutral surface",
            );
        }
    }

    fn set_webcam_output_mode(&mut self, mode: WebcamOutputMode, evt_tx: &Sender<WorkerEvent>) {
        self.webcam_mode = mode;
        Self::emit(evt_tx, WorkerEvent::WebcamOutputModeChanged(mode));
        if mode == WebcamOutputMode::Privacy {
            if let (Some(cam), Some(dims)) = (self.webcam.as_ref(), self.webcam_dims) {
                ensure_slate(
                    &mut self.privacy_slate_buf,
                    &mut self.privacy_slate_dims,
                    dims,
                    SlateKind::PrivacyPaused,
                );
                cam.publish_rgba(&self.privacy_slate_buf, dims);
            }
            self.publish_v4l2_slate(SlateKind::PrivacyPaused);
        }
    }

    fn v4l2_active(&self) -> bool {
        self.v4l2_label.is_some()
    }

    fn ensure_daemon_claimed(&mut self) {
        #[cfg(unix)]
        if self.daemon_ipc.is_none()
            && let Some(client) =
                DaemonIpcClient::try_connect_and_claim(None, DAEMON_CLAIM_TIMEOUT)
        {
            self.v4l2_direct = None;
            self.daemon_ipc = Some(client);
        }
    }

    fn release_daemon_claim(&mut self) {
        self.v4l2_direct = None;
        self.v4l2_label = None;
        #[cfg(unix)]
        {
            self.daemon_ipc = None;
        }
    }

    fn start_v4l2(&mut self, evt_tx: &Sender<WorkerEvent>) -> Option<String> {
        #[cfg(unix)]
        if self.daemon_ipc.is_some() {
            let label = DEFAULT_DAEMON_V4L2_LABEL.to_owned();
            self.v4l2_label = Some(label.clone());
            return Some(label);
        }

        if let Some(sink) = self.v4l2_direct.as_ref() {
            let label = sink.path().display().to_string();
            self.v4l2_label = Some(label.clone());
            return Some(label);
        }

        match V4l2LoopbackSink::open_auto_or_path(None, V4L2_DIMS, DEFAULT_WEBCAM_FPS) {
            Ok(sink) => {
                let label = sink.path().display().to_string();
                self.v4l2_direct = Some(sink);
                self.v4l2_label = Some(label.clone());
                Some(label)
            }
            Err(err) => {
                Self::notice(
                    evt_tx,
                    NoticeKind::Warning,
                    format!("V4L2 loopback unavailable ({err}); using PipeWire only"),
                );
                self.v4l2_label = None;
                None
            }
        }
    }

    fn publish_v4l2_rgba(&mut self, dims: FrameDimensions) {
        if !self.v4l2_active() {
            return;
        }
        if !crop_scale_rgba(&self.clean_rgba_buf, dims, V4L2_DIMS, &mut self.v4l2_scaled_rgba) {
            return;
        }
        rgba_to_format(
            &self.v4l2_scaled_rgba,
            V4L2_DIMS,
            PixelFormat::I420,
            &mut self.v4l2_i420_buf,
        );
        send_v4l2_i420(
            #[cfg(unix)]
            &mut self.daemon_ipc,
            &mut self.v4l2_direct,
            &mut self.v4l2_label,
            &self.v4l2_i420_buf,
        );
    }

    fn publish_v4l2_slate(&mut self, kind: SlateKind) {
        if !self.v4l2_active() {
            return;
        }
        let needs_render = !matches!(self.v4l2_slate_i420.as_ref(), Some((k, buf)) if *k == kind && !buf.is_empty());
        if needs_render {
            render_standby_slate_rgba(
                V4L2_DIMS.width,
                V4L2_DIMS.height,
                kind,
                &mut self.v4l2_scaled_rgba,
            );
            let mut buf = Vec::new();
            rgba_to_format(&self.v4l2_scaled_rgba, V4L2_DIMS, PixelFormat::I420, &mut buf);
            self.v4l2_slate_i420 = Some((kind, buf));
        }
        if let Some((_, buf)) = self.v4l2_slate_i420.as_ref() {
            send_v4l2_i420(
                #[cfg(unix)]
                &mut self.daemon_ipc,
                &mut self.v4l2_direct,
                &mut self.v4l2_label,
                buf,
            );
        }
    }

    fn emit_webcam_status(&self, evt_tx: &Sender<WorkerEvent>) {
        if let Some(cam) = self.webcam.as_ref() {
            let label = compose_webcam_node_name(cam.node_name(), self.v4l2_label.as_deref());
            Self::emit(
                evt_tx,
                WorkerEvent::WebcamStatus(WebcamStatus::from_stats(&label, cam.stats())),
            );
        } else if let Some(v4l2_label) = self.v4l2_label.as_deref() {
            Self::emit(
                evt_tx,
                WorkerEvent::WebcamStatus(WebcamStatus {
                    enabled: true,
                    streaming: true,
                    node_name: v4l2_label.to_owned(),
                    format_name: PixelFormat::I420.name().to_owned(),
                    frames_published: 0,
                    frames_delivered: 0,
                }),
            );
        } else {
            Self::emit(evt_tx, WorkerEvent::WebcamStatus(WebcamStatus::off()));
        }
    }

    fn connect(
        &mut self,
        selector: CameraSelector,
        auto_start_lv: bool,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        self.stop_webcam(evt_tx);
        self.session = SessionState::Disconnected;
        self.latest_frame.clear();
        self.recording = false;
        self.af_in_flight = None;
        self.ensure_daemon_claimed();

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

        self.model_display = format_model_display(&info.manufacturer, &info.model);
        let supports_lv = info
            .operations_supported
            .contains(&nikon::START_LIVE_VIEW.0)
            && info
                .operations_supported
                .contains(&nikon::GET_LIVE_VIEW_IMAGE.0);

        let battery_percent = session
            .get_prop_desc(DevicePropCode::BATTERY_LEVEL)
            .ok()
            .and_then(|d| match d.current_value {
                PropValue::UInt8(v) => Some(v),
                _ => None,
            });

        let mut props = Vec::with_capacity(INSPECTOR_PROPS.len());
        self.prop_cache.clear();
        for code in INSPECTOR_PROPS {
            if let Ok(desc) = session.get_prop_desc(code) {
                self.prop_cache.insert(code, desc.clone());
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

        if auto_start_lv && supports_lv {
            self.start_live_view(self.desired_lv_size, evt_tx);
            if self.auto_start_webcam && self.session.is_live_view() {
                let dims = self
                    .webcam_dims
                    .unwrap_or_else(|| default_lv_frame_dims(self.desired_lv_size));
                self.start_webcam(dims, evt_tx);
            }
        } else {
            Self::notice(
                evt_tx,
                NoticeKind::Success,
                format!("Connected to {}", self.model_display),
            );
        }
    }

    fn disconnect(&mut self, evt_tx: &Sender<WorkerEvent>) {
        self.stop_webcam(evt_tx);
        self.release_daemon_claim();
        if self.recording
            && let Some(session) = self.session.session_mut()
        {
            let _ = session.stop_movie_rec();
        }
        self.recording = false;
        self.af_in_flight = None;
        self.continuous_af_enabled = false;
        self.continuous_af.reset();
        self.focus_jog = 0.0;
        self.sequence.cancel();
        self.prop_cache.clear();
        self.clean_dims = None;
        self.last_header = None;
        self.latest_frame.clear();
        self.session = SessionState::Disconnected;
        Self::emit(evt_tx, WorkerEvent::Reconnecting(false));
        Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
        Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
        Self::emit(evt_tx, WorkerEvent::ContinuousAfState(false));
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
            SessionState::Disconnected | SessionState::Reconnecting { .. } => {
                Self::notice(evt_tx, NoticeKind::Warning, "Connect a camera first");
                return;
            }
        };

        let opts = LiveViewOptions {
            preferred_size: Some(size),
        };
        match NikonLiveView::start_with_options(session, opts) {
            Ok(lv) => {
                let now = Instant::now();
                self.fps_window_start = now;
                self.fps_window_frames = 0;
                self.current_fps = 0.0;
                self.last_frame_at = now;
                self.continuous_af.reset();
                self.session = SessionState::LiveView { lv, selector, size };
                Self::emit(evt_tx, WorkerEvent::LiveViewState { active: true, size });
                Self::notice(
                    evt_tx,
                    NoticeKind::Success,
                    format!("{} Live View active", self.model_display),
                );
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
        self.af_in_flight = None;
        self.latest_frame.clear();
        Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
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
        if matches!(self.session, SessionState::LiveView { .. }) {
            match self.apply_prop_smart(
                nikon::LIVE_VIEW_IMAGE_SIZE,
                &PropValue::UInt8(size as u8),
                evt_tx,
            ) {
                Ok(()) => {
                    if let SessionState::LiveView {
                        size: active_size, ..
                    } = &mut self.session
                    {
                        *active_size = size;
                    }
                    self.continuous_af.reset();
                    Self::emit(evt_tx, WorkerEvent::LiveViewState { active: true, size });
                }
                Err(err) => {
                    self.sync_prop_desc(nikon::LIVE_VIEW_IMAGE_SIZE, evt_tx);
                    Self::notice(
                        evt_tx,
                        NoticeKind::Warning,
                        format!("Live View size change failed: {err}"),
                    );
                }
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
        if self.webcam.is_some() || self.v4l2_active() {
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
        let v4l2_label = self.start_v4l2(evt_tx);
        let cfg = VirtualWebcamConfig::new(&self.model_display, dims, DEFAULT_WEBCAM_FPS);
        match VirtualWebcam::start(cfg) {
            Ok(cam) => {
                let display_name =
                    compose_webcam_node_name(cam.node_name(), v4l2_label.as_deref());
                self.webcam_dims = Some(dims);
                self.webcam = Some(cam);
                self.last_webcam_report = Instant::now();
                self.emit_webcam_status(evt_tx);
                Self::notice(
                    evt_tx,
                    NoticeKind::Success,
                    format!("Webcam active: {display_name}"),
                );
            }
            Err(err) => {
                self.last_webcam_report = Instant::now();
                self.emit_webcam_status(evt_tx);
                if let Some(label) = v4l2_label {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Warning,
                        format!("PipeWire webcam failed ({err}); V4L2 active on {label}"),
                    );
                } else {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Error,
                        format!("PipeWire webcam failed: {err}"),
                    );
                }
            }
        }
    }

    fn stop_pipewire_only(&mut self) {
        if let Some(cam) = self.webcam.take() {
            cam.stop();
            self.webcam_dims = None;
        }
    }

    fn stop_webcam(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let had_pw = self.webcam.is_some();
        let had_v4l2 = self.v4l2_active();
        if had_v4l2 {
            self.publish_v4l2_slate(SlateKind::PrivacyPaused);
            self.v4l2_direct = None;
            self.v4l2_label = None;
        }
        self.stop_pipewire_only();
        if had_pw || had_v4l2 {
            Self::emit(evt_tx, WorkerEvent::WebcamStatus(WebcamStatus::off()));
        }
    }

    fn set_property(
        &mut self,
        code: DevicePropCode,
        value: &PropValue,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        if let Err(err) = self.apply_prop_smart(code, value, evt_tx) {
            self.sync_prop_desc(code, evt_tx);
            Self::notice(
                evt_tx,
                NoticeKind::Warning,
                describe_set_prop_error(code, value, &err),
            );
            return;
        }
        if matches!(
            code,
            DevicePropCode::EXPOSURE_INDEX
                | nikon::ISO_AUTO
                | DevicePropCode::EXPOSURE_PROGRAM_MODE
                | DevicePropCode::F_NUMBER
                | DevicePropCode::EXPOSURE_TIME
                | DevicePropCode::EXPOSURE_BIAS_COMPENSATION
        ) {
            for coupled in [
                DevicePropCode::EXPOSURE_TIME,
                DevicePropCode::F_NUMBER,
                DevicePropCode::EXPOSURE_INDEX,
            ] {
                if coupled != code {
                    self.sync_prop_desc(coupled, evt_tx);
                }
            }
        }
        if code == nikon::LIVE_VIEW_AF_FOCUS
            && self.continuous_af_enabled
            && !matches!(value, PropValue::UInt8(1 | 2))
        {
            self.continuous_af_enabled = false;
            self.continuous_af.reset();
            if self.af_in_flight.is_some()
                && let Some(session) = self.session.session_mut()
            {
                let _ = session.cancel_autofocus();
                self.af_in_flight = None;
                Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
            }
            Self::emit(evt_tx, WorkerEvent::ContinuousAfState(false));
        }
        if let Some(session) = self.session.session_mut()
            && let Ok(bat) = session.get_prop_desc(DevicePropCode::BATTERY_LEVEL)
            && let PropValue::UInt8(pct) = bat.current_value
        {
            Self::emit(evt_tx, WorkerEvent::BatteryUpdated(pct));
        }
    }

    fn capture_ram(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let live_view_active = self.session.is_live_view();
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
            Err(err) => {
                let ctx = probe_camera_action_context(session, live_view_active, &err, false);
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    describe_capture_error(CaptureTarget::Ram, &err, ctx),
                );
            }
        }
    }

    fn capture_card(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let live_view_active = self.session.is_live_view();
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
            Err(err) => {
                let ctx = probe_camera_action_context(session, live_view_active, &err, false);
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    describe_capture_error(CaptureTarget::Card, &err, ctx),
                );
            }
        }
    }

    fn set_movie_recording(&mut self, start: bool, evt_tx: &Sender<WorkerEvent>) {
        let live_view_active = self.session.is_live_view();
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
                let ctx = probe_camera_action_context(session, live_view_active, &err, start);
                Self::notice(
                    evt_tx,
                    NoticeKind::Error,
                    describe_movie_error(start, &err, ctx),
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

    fn poll_autofocus_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let Some(started_at) = self.af_in_flight else {
            return;
        };
        if self.last_af_poll.elapsed() < AF_POLL_INTERVAL {
            return;
        }
        self.last_af_poll = Instant::now();
        let finished = if started_at.elapsed() >= AF_TIMEOUT {
            true
        } else if let Some(session) = self.session.session_mut() {
            matches!(session.poll_autofocus_complete(), Ok(true) | Err(_))
        } else {
            true
        };
        if finished {
            self.af_in_flight = None;
            self.continuous_af.on_af_finished(Instant::now());
            Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
        }
    }

    fn maybe_run_continuous_af(
        &mut self,
        dims: FrameDimensions,
        header: Option<LiveViewHeaderInfo>,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        if !self.continuous_af_enabled || self.af_in_flight.is_some() {
            return;
        }
        self.caf_frame_counter = self.caf_frame_counter.saturating_add(1);
        if self.caf_frame_counter < CAF_MEASURE_EVERY_FRAMES {
            return;
        }
        self.caf_frame_counter = 0;
        let roi = roi_from_header(dims, header);
        let metrics = measure_rgba_focus(&self.clean_rgba_buf, dims, roi);
        if self.continuous_af.observe_frame(metrics, Instant::now()) {
            self.run_autofocus(evt_tx);
        }
    }

    fn poll_nikon_events_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if self.last_event_poll.elapsed() < NIKON_EVENT_POLL_INTERVAL {
            return;
        }
        self.last_event_poll = Instant::now();
        let events = match self.session.session_mut() {
            Some(session) => match session.poll_nikon_events() {
                Ok(ev) => ev,
                Err(_) => return,
            },
            None => return,
        };
        for ev in events {
            if ev.code == EventCode::DEVICE_PROP_CHANGED
                && let Some(&raw_code) = ev.params().first()
                && let Ok(code_u16) = u16::try_from(raw_code)
            {
                let code = DevicePropCode(code_u16);
                if code == DevicePropCode::BATTERY_LEVEL {
                    if let Some(session) = self.session.session_mut()
                        && let Ok(bat) = session.get_prop_desc(DevicePropCode::BATTERY_LEVEL)
                        && let PropValue::UInt8(pct) = bat.current_value
                    {
                        Self::emit(evt_tx, WorkerEvent::BatteryUpdated(pct));
                    }
                } else if INSPECTOR_PROPS.contains(&code) {
                    self.sync_prop_desc(code, evt_tx);
                }
            }
        }
    }

    fn step_sequence(&mut self, evt_tx: &Sender<WorkerEvent>) {
        if !self.sequence.is_active() {
            return;
        }
        let now = Instant::now();
        match self.sequence.next_action(now) {
            SequenceAction::DriveLens { direction, step } => {
                if let Some(session) = self.session.session_mut() {
                    if let Err(err) = session.drive_lens(direction, step) {
                        self.sequence.cancel();
                        Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
                        Self::notice(
                            evt_tx,
                            NoticeKind::Error,
                            format!("Focus stack halted: {err}"),
                        );
                        return;
                    }
                    self.sequence.on_step_done(now);
                    self.emit_sequence_progress(evt_tx);
                }
            }
            SequenceAction::Capture { target } => {
                match target {
                    SeqCaptureTarget::PcRam => self.capture_ram(evt_tx),
                    SeqCaptureTarget::Card => self.capture_card(evt_tx),
                }
                self.sequence.on_step_done(Instant::now());
                self.emit_sequence_progress(evt_tx);
            }
            SequenceAction::Wait => {}
            SequenceAction::Completed => {
                Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
            }
        }
    }

    fn emit_sequence_progress(&self, evt_tx: &Sender<WorkerEvent>) {
        if self.sequence.is_active() {
            Self::emit(
                evt_tx,
                WorkerEvent::SequenceProgress(Some(self.sequence.progress())),
            );
        } else {
            Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
            Self::notice(evt_tx, NoticeKind::Success, "Capture sequence completed");
        }
    }

    fn enter_reconnecting(&mut self, selector: CameraSelector, evt_tx: &Sender<WorkerEvent>) {
        self.af_in_flight = None;
        self.focus_jog = 0.0;
        self.sequence.cancel();
        self.last_reconnect_probe = Instant::now();
        self.session = SessionState::Reconnecting { selector };
        Self::emit(evt_tx, WorkerEvent::AutofocusActive(false));
        Self::emit(evt_tx, WorkerEvent::SequenceProgress(None));
        Self::emit(evt_tx, WorkerEvent::Reconnecting(true));
        self.publish_reconnect_slate();
        Self::notice(
            evt_tx,
            NoticeKind::Warning,
            "USB connection lost — waiting to reconnect…",
        );
    }

    fn publish_reconnect_slate(&mut self) {
        if let (Some(cam), Some(dims)) = (self.webcam.as_ref(), self.webcam_dims) {
            ensure_slate(
                &mut self.reconnect_slate_buf,
                &mut self.reconnect_slate_dims,
                dims,
                SlateKind::Reconnecting,
            );
            cam.publish_rgba(&self.reconnect_slate_buf, dims);
        }
        self.publish_v4l2_slate(SlateKind::Reconnecting);
    }

    fn probe_reconnect_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        let SessionState::Reconnecting { selector } = &self.session else {
            return;
        };
        let selector = selector.clone();
        if self.last_reconnect_probe.elapsed() < RECONNECT_INTERVAL {
            return;
        }
        self.last_reconnect_probe = Instant::now();
        self.publish_reconnect_slate();

        let Ok(cameras) = camdriver_usb::list_cameras() else {
            return;
        };
        let found = cameras.iter().any(|c| match &selector {
            CameraSelector::First => true,
            CameraSelector::Serial(s) => c.serial_number.as_deref() == Some(s.as_str()),
            CameraSelector::VidPid {
                vendor_id,
                product_id,
            } => c.vendor_id == *vendor_id && c.product_id == *product_id,
            _ => false,
        });
        if !found {
            return;
        }
        Self::emit(evt_tx, WorkerEvent::Cameras(cameras));
        let keep_webcam = self.webcam.is_some() || self.v4l2_active();
        let prev_auto = self.auto_start_webcam;
        self.auto_start_webcam = keep_webcam || prev_auto;
        self.connect(selector, true, evt_tx);
        self.auto_start_webcam = prev_auto;
        if !self.session.is_reconnecting() && self.session.session_mut().is_some() {
            Self::emit(evt_tx, WorkerEvent::Reconnecting(false));
        }
    }

    fn poll_live_view_step(&mut self, evt_tx: &Sender<WorkerEvent>) {
        self.poll_autofocus_step(evt_tx);
        self.poll_focus_jog_step(evt_tx);
        self.poll_nikon_events_step(evt_tx);
        self.step_sequence(evt_tx);

        let preferred_size = self.desired_lv_size;
        let webcam_on = self.webcam.is_some() || self.v4l2_active();
        let keep_awake = self.resilience.keep_lv_awake || webcam_on;
        let should_reconnect = self.resilience.auto_reconnect || webcam_on;
        let selector = self.session.selector();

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
                self.handle_live_view_error(&err, preferred_size, keep_awake, should_reconnect, selector, evt_tx);
                return;
            }
        };

        let header = frame.parse_d850_header();
        self.last_header = header;
        let dims = match self.decoder.decode_rgba(frame.jpeg, &mut self.clean_rgba_buf) {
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
        self.process_decoded_live_view_frame(dims, header, evt_tx);
    }

    fn handle_live_view_error(
        &mut self,
        err: &UsbError,
        preferred_size: LiveViewSize,
        keep_awake: bool,
        should_reconnect: bool,
        selector: Option<CameraSelector>,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        if matches!(
            err,
            UsbError::Ptp(PtpError::DeviceResponse(nikon::NOT_LIVE_VIEW))
        ) && keep_awake
            && let SessionState::LiveView { lv, .. } = &mut self.session
        {
            match lv.restart_after_standby(Some(preferred_size)) {
                Ok(()) => {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Info,
                        "Live View resumed after standby timeout",
                    );
                }
                Err(restart_err) => {
                    Self::notice(
                        evt_tx,
                        NoticeKind::Error,
                        format!("Live View standby recovery failed: {restart_err}"),
                    );
                    self.stop_live_view(evt_tx);
                }
            }
            return;
        }
        if matches!(
            err,
            UsbError::Transfer(_) | UsbError::Io(_) | UsbError::NoCameraFound
        ) && should_reconnect
            && let Some(sel) = selector
        {
            self.enter_reconnecting(sel, evt_tx);
            return;
        }
        Self::notice(evt_tx, NoticeKind::Error, format!("Live View error: {err}"));
        self.stop_live_view(evt_tx);
    }

    fn process_decoded_live_view_frame(
        &mut self,
        dims: FrameDimensions,
        header: Option<LiveViewHeaderInfo>,
        evt_tx: &Sender<WorkerEvent>,
    ) {
        self.clean_dims = Some(dims);

        // 1. Apply StreamTrimLut in place (zero-cost no-op at (0, 0, 0)).
        self.trim_lut.apply_rgba_in_place(&mut self.clean_rgba_buf);

        // Reconfigure PipeWire cleanly if camera JPEG resolution changes (V4L2 stays 1280x720).
        if self.webcam.is_some() && self.webcam_dims != Some(dims) {
            self.stop_pipewire_only();
            self.start_webcam(dims, evt_tx);
        }

        // 2. Feed PipeWire and V4L2 using clean (pre-overlay) RGBA or standby slate.
        if self.webcam.is_some() || self.v4l2_active() {
            match self.webcam_mode {
                WebcamOutputMode::Live => {
                    if let Some(cam) = self.webcam.as_ref() {
                        cam.publish_rgba(&self.clean_rgba_buf, dims);
                    }
                    self.publish_v4l2_rgba(dims);
                }
                WebcamOutputMode::Frozen => {}
                WebcamOutputMode::Privacy => {
                    if let Some(cam) = self.webcam.as_ref() {
                        ensure_slate(
                            &mut self.privacy_slate_buf,
                            &mut self.privacy_slate_dims,
                            dims,
                            SlateKind::PrivacyPaused,
                        );
                        cam.publish_rgba(&self.privacy_slate_buf, dims);
                    }
                    self.publish_v4l2_slate(SlateKind::PrivacyPaused);
                }
            }
            if self.last_webcam_report.elapsed() >= Duration::from_millis(250) {
                self.last_webcam_report = Instant::now();
                self.emit_webcam_status(evt_tx);
            }
        }

        // Continuous AF scene-change watchdog (~100 ms cadence).
        self.maybe_run_continuous_af(dims, header, evt_tx);

        // 3. Histogram (every 2nd frame) + local-only preview overlays.
        self.histogram_frame_counter = self.histogram_frame_counter.wrapping_add(1);
        let histogram = (self.histogram_frame_counter % 2 == 1)
            .then(|| LuminanceHistogram::from_rgba(&self.clean_rgba_buf, dims.width, dims.height));

        self.preview_rgba_buf.resize(self.clean_rgba_buf.len(), 0);
        self.preview_rgba_buf.copy_from_slice(&self.clean_rgba_buf);
        apply_preview_overlays_in_place(
            &mut self.preview_rgba_buf,
            dims.width,
            dims.height,
            self.preview_overlays,
            self.ghost_frame.as_deref(),
        );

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

        self.latest_frame.publish(
            self.preview_rgba_buf.clone(),
            dims.width,
            dims.height,
            self.current_fps,
            header,
            histogram,
        );

        let frame_elapsed = self.last_frame_at.elapsed();
        if frame_elapsed < LV_TARGET_INTERVAL {
            thread::sleep(LV_TARGET_INTERVAL.saturating_sub(frame_elapsed));
        }
        self.last_frame_at = Instant::now();
    }
}

fn roi_from_header(dims: FrameDimensions, header: Option<LiveViewHeaderInfo>) -> FocusRoi {
    let af_box = header.and_then(|h| {
        if h.frame_width == 0 || h.frame_height == 0 || h.af_width == 0 || h.af_height == 0 {
            return None;
        }
        let cx = u32::from(h.af_center_x).saturating_mul(dims.width) / u32::from(h.frame_width);
        let cy = u32::from(h.af_center_y).saturating_mul(dims.height) / u32::from(h.frame_height);
        let w = u32::from(h.af_width).saturating_mul(dims.width) / u32::from(h.frame_width);
        let h_px = u32::from(h.af_height).saturating_mul(dims.height) / u32::from(h.frame_height);
        Some((cx, cy, w, h_px))
    });
    FocusRoi::from_box_or_center(dims, af_box)
}

fn run_worker(
    cmd_rx: &Receiver<WorkerCmd>,
    evt_tx: &Sender<WorkerEvent>,
    latest_frame: &LatestGuiFrame,
    auto_start_webcam: bool,
    initial_trim: StreamTrim,
    initial_overlays: PreviewOverlayConfig,
    resilience: ResilienceFlags,
) {
    let mut rt = WorkerRuntime::new(
        latest_frame,
        auto_start_webcam,
        initial_trim,
        initial_overlays,
        resilience,
    );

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
            let wait = idle_wait_timeout(&rt);
            match cmd_rx.recv_timeout(wait) {
                Ok(cmd) => {
                    if !rt.handle_command(cmd, evt_tx) {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if rt.session.is_reconnecting() {
                rt.probe_reconnect_step(evt_tx);
            } else if rt.session.session_mut().is_some() {
                rt.poll_focus_jog_step(evt_tx);
                rt.poll_nikon_events_step(evt_tx);
                rt.step_sequence(evt_tx);
            }
        }
    }
}

fn idle_wait_timeout(rt: &WorkerRuntime<'_>) -> Duration {
    if rt.focus_jog.abs() >= 0.03 {
        return FOCUS_JOG_INTERVAL;
    }
    if let Some(due) = rt.sequence.next_due() {
        return due
            .saturating_duration_since(Instant::now())
            .min(IDLE_TICK_INTERVAL)
            .max(Duration::from_millis(10));
    }
    if rt.sequence.is_active() {
        return Duration::from_millis(20);
    }
    IDLE_TICK_INTERVAL
}

const fn fallback_sensor_header() -> LiveViewHeaderInfo {
    LiveViewHeaderInfo {
        jpeg_width: 1024,
        jpeg_height: 680,
        frame_width: 8256,
        frame_height: 5504,
        display_width: 8256,
        display_height: 5504,
        display_center_x: 4128,
        display_center_y: 2752,
        af_width: 0,
        af_height: 0,
        af_center_x: 4128,
        af_center_y: 2752,
        focus_state: 0,
        zoom_active: false,
    }
}

/// Maps normalized focus-jog slider velocity (`-1.0..=1.0`) to lens drive direction and quadratic step.
#[must_use]
pub fn focus_jog_step(velocity: f32) -> Option<(LensDriveDirection, u16)> {
    if !velocity.is_finite() || velocity.abs() < 0.03 {
        return None;
    }
    let v = velocity.clamp(-1.0, 1.0);
    let dir = if v < 0.0 {
        LensDriveDirection::Closer
    } else {
        LensDriveDirection::Farther
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let step = ((v.abs() * v.abs()) * 800.0).round().clamp(12.0, 800.0) as u16;
    Some((dir, step))
}

fn send_v4l2_i420(
    #[cfg(unix)] daemon_ipc: &mut Option<DaemonIpcClient>,
    v4l2_direct: &mut Option<V4l2LoopbackSink>,
    v4l2_label: &mut Option<String>,
    data: &[u8],
) {
    #[cfg(unix)]
    if let Some(client) = daemon_ipc.as_mut() {
        if client.send_i420_frame(V4L2_DIMS, data).is_err() {
            *daemon_ipc = None;
            *v4l2_label = None;
        }
        return;
    }
    if let Some(sink) = v4l2_direct.as_mut() {
        let _ = sink.write_i420(data);
    }
}

fn compose_webcam_node_name(pw_node: &str, v4l2_label: Option<&str>) -> String {
    match v4l2_label {
        Some(v4l2) => format!("{pw_node} / {v4l2}"),
        None => pw_node.to_owned(),
    }
}

fn ensure_slate(
    buf: &mut Vec<u8>,
    cached_dims: &mut Option<FrameDimensions>,
    dims: FrameDimensions,
    kind: SlateKind,
) {
    if *cached_dims == Some(dims) && !buf.is_empty() {
        return;
    }
    render_standby_slate_rgba(dims.width, dims.height, kind, buf);
    *cached_dims = Some(dims);
}

fn copy_png_to_clipboard_async(png_bytes: Vec<u8>) {
    let _ = thread::Builder::new()
        .name("camdriver-wl-copy".to_owned())
        .spawn(move || {
            let Ok(mut child) = Command::new("wl-copy")
                .args(["--type", "image/png"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&png_bytes);
            }
            let _ = child.wait();
        });
}

/// Formats a concise display name such as `"Nikon D850"` from PTP manufacturer/model strings.
#[must_use]
pub fn format_model_display(manufacturer: &str, model: &str) -> String {
    let mfg = manufacturer.trim();
    let trimmed_model = model.trim();
    if trimmed_model.is_empty() {
        return "PTP Camera".to_owned();
    }
    let mfg_short = if mfg.to_ascii_lowercase().contains("nikon") {
        "Nikon"
    } else {
        mfg
    };
    if mfg_short.is_empty()
        || trimmed_model
            .to_ascii_lowercase()
            .contains(&mfg_short.to_ascii_lowercase())
    {
        trimmed_model.to_owned()
    } else {
        format!("{mfg_short} {trimmed_model}")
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    Card,
    Ram,
}

#[derive(Debug, Clone, Copy, Default)]
struct CameraActionContext {
    live_view_active: bool,
    /// Nikon `LiveViewSelector` (`0xD1A6`): `Some(0)` = Photo/Still, `Some(1)` = Movie.
    live_view_selector: Option<u8>,
    /// `Some(false)` when the camera reports zero storage volumes (no card inserted).
    has_storage: Option<bool>,
    /// Nikon `MovieRecProhibitCondition` (`0xD0A4`) bitmask, when non-zero.
    movie_rec_prohibit: Option<u32>,
}

fn probe_camera_action_context(
    session: &mut UsbPtpSession,
    live_view_active: bool,
    err: &UsbError,
    check_movie_props: bool,
) -> CameraActionContext {
    let mut ctx = CameraActionContext {
        live_view_active,
        live_view_selector: None,
        has_storage: None,
        movie_rec_prohibit: None,
    };

    let should_probe = matches!(
        err,
        UsbError::Ptp(PtpError::DeviceResponse(
            nikon::INVALID_STATUS
                | nikon::NOT_LIVE_VIEW
                | ResponseCode::ACCESS_DENIED
                | ResponseCode::STORE_NOT_AVAILABLE
        ))
    );
    if !should_probe {
        return ctx;
    }

    if check_movie_props {
        if let Ok(PropValue::UInt8(selector)) =
            session.get_prop_value(nikon::LIVE_VIEW_SELECTOR, DataTypeCode::UINT8)
        {
            ctx.live_view_selector = Some(selector);
        }
        if let Ok(PropValue::UInt32(mask)) =
            session.get_prop_value(nikon::MOVIE_REC_PROHIBIT_CONDITION, DataTypeCode::UINT32)
            && mask != 0
        {
            ctx.movie_rec_prohibit = Some(mask);
        }
    }

    if let Ok(ids) = session.storage_ids() {
        ctx.has_storage = Some(!ids.is_empty());
    }

    ctx
}

fn friendly_usb_error(err: &UsbError) -> String {
    match err {
        UsbError::NoCameraFound => "no camera is connected".to_owned(),
        UsbError::Timeout(_) => "the camera took too long to respond".to_owned(),
        UsbError::Transfer(_) | UsbError::Io(_) => {
            "USB communication with the camera failed — check the cable and try again".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY)) => {
            "the camera is busy — wait a moment and try again".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::OPERATION_NOT_SUPPORTED)) => {
            "this camera does not support this action over USB".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_FULL)) => {
            "the memory card is full".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_READ_ONLY)) => {
            "the memory card is write-protected".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_NOT_AVAILABLE)) => {
            "no memory card is inserted".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)) => {
            "the camera denied this action in its current mode".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)) => {
            "the camera is not ready for this action in its current mode".to_owned()
        }
        other => other.to_string(),
    }
}

fn describe_movie_error(start: bool, err: &UsbError, ctx: CameraActionContext) -> String {
    if !start {
        return match err {
            UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)) => {
                "Movie recording is not currently active.".to_owned()
            }
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY)) => {
                "Camera is busy — try stopping recording again in a moment.".to_owned()
            }
            _ => format!("Could not stop movie recording: {}", friendly_usb_error(err)),
        };
    }

    match err {
        UsbError::Ptp(PtpError::DeviceResponse(nikon::NOT_LIVE_VIEW)) => {
            "Turn on Live View before starting movie recording.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS))
            if !ctx.live_view_active =>
        {
            "Turn on Live View before starting movie recording.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS))
            if ctx.live_view_selector == Some(0) =>
        {
            "Camera is in Photo Live View mode. Switch the Live View selector on the camera to Movie mode, then try again.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_NOT_AVAILABLE)) => {
            "Cannot start movie recording: no memory card detected. Insert a memory card and try again.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(
            nikon::INVALID_STATUS | ResponseCode::ACCESS_DENIED,
        )) if ctx.has_storage == Some(false) => {
            "Cannot start movie recording: no memory card detected. Insert a memory card and try again.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_FULL)) => {
            "Cannot start movie recording: memory card is full.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_READ_ONLY)) => {
            "Cannot start movie recording: memory card is write-protected. Unlock the card switch and try again.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)) => {
            if let Some(mask) = ctx.movie_rec_prohibit {
                if let Some(reason) = nikon::describe_movie_rec_prohibit_condition(mask) {
                    return format!("Cannot start movie recording: {reason}.");
                }
                return format!(
                    "Camera is blocking remote movie recording in its current state (prohibit flag 0x{mask:04X}). Check camera menu settings (such as HDMI output or exposure mode), or start recording from the camera body."
                );
            }
            if ctx.live_view_selector == Some(1) && ctx.has_storage == Some(true) {
                "Camera is blocking remote movie recording in its current state. Check camera menu settings (such as HDMI output or exposure mode), or start recording from the camera body.".to_owned()
            } else {
                "Camera cannot start movie recording right now. Switch the camera's Live View selector to Movie mode, make sure a writable memory card is inserted, and try again.".to_owned()
            }
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)) => {
            "Camera blocked movie recording. Make sure a writable memory card is inserted and the camera is in Movie Live View mode.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY)) => {
            "Camera is busy — wait a moment and try recording again.".to_owned()
        }
        UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::OPERATION_NOT_SUPPORTED)) => {
            "This camera does not support remote movie recording over USB.".to_owned()
        }
        _ => format!("Could not start movie recording: {}", friendly_usb_error(err)),
    }
}

fn describe_capture_error(
    target: CaptureTarget,
    err: &UsbError,
    ctx: CameraActionContext,
) -> String {
    match (target, err) {
        (_, UsbError::Ptp(PtpError::DeviceResponse(nikon::OUT_OF_FOCUS))) => {
            "Capture cancelled: camera could not lock focus.".to_owned()
        }
        (_, UsbError::Ptp(PtpError::DeviceResponse(nikon::SHUTTER_SPEED_BULB))) => {
            "Cannot capture while shutter speed is set to Bulb.".to_owned()
        }
        (_, UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => {
            "Camera is busy — wait a moment and try capturing again.".to_owned()
        }
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_NOT_AVAILABLE)),
        ) => "Cannot capture to card: no memory card detected. Insert a memory card and try again."
            .to_owned(),
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)),
        ) if ctx.has_storage == Some(false) => {
            "Cannot capture to card: no memory card detected. Insert a memory card and try again."
                .to_owned()
        }
        (CaptureTarget::Card, UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_FULL))) => {
            "Cannot capture to card: memory card is full.".to_owned()
        }
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_READ_ONLY)),
        ) => "Cannot capture to card: memory card is write-protected. Unlock the card switch and try again.".to_owned(),
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)),
        ) if ctx.live_view_active => {
            "Cannot capture to card right now. Make sure a writable memory card is inserted, or stop Live View and try again.".to_owned()
        }
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)),
        ) => "Cannot capture to card: make sure a writable memory card is inserted and unlocked."
            .to_owned(),
        (
            CaptureTarget::Card,
            UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)),
        ) => "Camera cannot take a photo right now. Check the mode dial, lens attachment, and memory card, then try again.".to_owned(),
        (CaptureTarget::Card, UsbError::Timeout(_)) => {
            "Capture to card timed out waiting for the camera to finish.".to_owned()
        }
        (CaptureTarget::Card, _) => {
            format!("Capture to card failed: {}", friendly_usb_error(err))
        }
        (
            CaptureTarget::Ram,
            UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)),
        ) => "Camera cannot capture to computer right now. Check the mode dial and lens attachment, then try again.".to_owned(),
        (
            CaptureTarget::Ram,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED)),
        ) => "Camera denied capture to computer. Check the shooting mode and lens attachment."
            .to_owned(),
        (
            CaptureTarget::Ram,
            UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::OPERATION_NOT_SUPPORTED)),
        ) => "This camera does not support capturing directly to computer RAM over USB.".to_owned(),
        (CaptureTarget::Ram, UsbError::Timeout(_)) => {
            "Capture to computer timed out waiting for the image from the camera.".to_owned()
        }
        (CaptureTarget::Ram, _) => {
            format!("Capture to RAM failed: {}", friendly_usb_error(err))
        }
    }
}

fn describe_set_prop_error(
    code: DevicePropCode,
    value: &PropValue,
    err: &camdriver_usb::UsbError,
) -> String {
    if matches!(
        err,
        camdriver_usb::UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED))
    ) && matches!(code, nikon::LIVE_VIEW_AF_FOCUS | nikon::AUTOFOCUS_MODE)
    {
        return if matches!(value, PropValue::UInt8(3 | 4)) {
            "Manual focus mode is controlled by the physical AF/M switch on the camera body or lens (in AF-S, Near/Far buttons still step focus electronically)".to_owned()
        } else {
            "Cannot change AF mode while the physical camera body or lens AF/M switch is set to M (0x200F AccessDenied)".to_owned()
        };
    }
    format!("Failed to set {code}: {err}")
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
#[allow(clippy::unwrap_used)]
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
            WorkerCmd::Bootstrap | WorkerCmd::RefreshCameras => CommandRoute::Discovery,
            WorkerCmd::Connect(_) | WorkerCmd::Disconnect | WorkerCmd::SetResilience(_) => {
                CommandRoute::SessionLifecycle
            }
            WorkerCmd::StartLiveView(_)
            | WorkerCmd::StopLiveView
            | WorkerCmd::SetLiveViewSize(_)
            | WorkerCmd::SetLiveViewZoom(_)
            | WorkerCmd::SetPreviewOverlays(_)
            | WorkerCmd::SetGhostFrame(_)
            | WorkerCmd::SetStreamTrim(_)
            | WorkerCmd::SampleWbEyedropper { .. } => CommandRoute::LiveViewStream,
            WorkerCmd::SetWebcamEnabled(_)
            | WorkerCmd::SetWebcamOutputMode(_)
            | WorkerCmd::SetAutoStartWebcam(_) => CommandRoute::Webcam,
            WorkerCmd::SetProperty { .. } => CommandRoute::DeviceProperty,
            WorkerCmd::Autofocus
            | WorkerCmd::CancelAutofocus
            | WorkerCmd::SetContinuousAf(_)
            | WorkerCmd::ClickToFocus { .. }
            | WorkerCmd::SetFocusJog(_)
            | WorkerCmd::DriveLens { .. } => CommandRoute::LensControl,
            WorkerCmd::TakeSnapshot
            | WorkerCmd::CaptureRam
            | WorkerCmd::CaptureCard
            | WorkerCmd::SetMovieRecording(_)
            | WorkerCmd::StartSequence(_)
            | WorkerCmd::CancelSequence => CommandRoute::Capture,
            WorkerCmd::RefreshStorage | WorkerCmd::DownloadObject { .. } => CommandRoute::Storage,
            WorkerCmd::Shutdown => CommandRoute::Shutdown,
        }
    }

    #[test]
    fn routes_all_worker_commands_to_expected_subsystems() {
        assert_eq!(route_command(&WorkerCmd::Bootstrap), CommandRoute::Discovery);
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
            route_command(&WorkerCmd::SetContinuousAf(true)),
            CommandRoute::LensControl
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
    fn mailbox_keeps_only_latest_frame() {
        let mailbox = LatestGuiFrame::default();
        mailbox.publish(vec![1; 16], 2, 2, 29.0, None, None);
        mailbox.publish(vec![2; 16], 2, 2, 30.0, None, None);
        let got = mailbox.take().unwrap();
        assert!(got.rgba.iter().all(|&b| b == 2));
        assert!(mailbox.take().is_none());
    }

    #[test]
    fn focus_jog_step_uses_deadzone_and_quadratic_curve() {
        assert_eq!(focus_jog_step(0.0), None);
        assert_eq!(focus_jog_step(0.02), None);
        assert_eq!(focus_jog_step(-0.02), None);
        assert_eq!(focus_jog_step(f32::NAN), None);
        assert_eq!(focus_jog_step(-0.5), Some((LensDriveDirection::Closer, 200)));
        assert_eq!(focus_jog_step(0.5), Some((LensDriveDirection::Farther, 200)));
        assert_eq!(focus_jog_step(1.0), Some((LensDriveDirection::Farther, 800)));
        assert_eq!(focus_jog_step(-1.0), Some((LensDriveDirection::Closer, 800)));
        assert_eq!(focus_jog_step(0.03), Some((LensDriveDirection::Farther, 12)));
    }

    #[test]
    fn normalizes_model_display_and_formats_sizes() {
        assert_eq!(format_model_display("Nikon Corporation", "D850"), "Nikon D850");
        assert_eq!(format_model_display("Nikon", "NIKON D850"), "NIKON D850");
        assert_eq!(sanitize_filename("../../DSC_0001.JPG"), "DSC_0001.JPG");
        assert_eq!(sanitize_filename("  "), "capture.bin");
        assert_eq!(format_bytes(850), "850 B");
        assert_eq!(format_bytes(24_500), "24.5 KB");
        assert_eq!(format_bytes(14_800_000), "14.8 MB");
        assert_eq!(format_bytes(89_400_000_000), "89.4 GB");
    }

    #[test]
    fn describes_nikon_af_access_denied_errors_actionably() {
        let access_denied =
            camdriver_usb::UsbError::Ptp(ptp_core::PtpError::DeviceResponse(
                ptp_core::ResponseCode::ACCESS_DENIED,
            ));

        let mf_msg = describe_set_prop_error(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(4),
            &access_denied,
        );
        assert!(mf_msg.contains("physical AF/M switch"));
        assert!(mf_msg.contains("Near/Far"));

        let af_msg = describe_set_prop_error(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(2),
            &access_denied,
        );
        assert!(af_msg.contains("AF/M switch is set to M"));
        assert!(af_msg.contains("0x200F"));

        let generic_msg = describe_set_prop_error(
            DevicePropCode::EXPOSURE_INDEX,
            &PropValue::UInt16(400),
            &access_denied,
        );
        assert!(generic_msg.starts_with("Failed to set "));
    }

    #[test]
    fn describes_movie_recording_errors_in_plain_language() {
        let invalid_status = UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS));
        let not_lv = UsbError::Ptp(PtpError::DeviceResponse(nikon::NOT_LIVE_VIEW));
        let store_full = UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::STORE_FULL));

        let lv_off = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: false,
                ..CameraActionContext::default()
            },
        );
        assert!(lv_off.contains("Turn on Live View"));
        assert!(!lv_off.contains("0xA004"));

        let not_lv_msg = describe_movie_error(true, &not_lv, CameraActionContext::default());
        assert!(not_lv_msg.contains("Turn on Live View"));

        let photo_lv = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: true,
                live_view_selector: Some(0),
                has_storage: Some(true),
                movie_rec_prohibit: None,
            },
        );
        assert!(photo_lv.contains("Photo Live View"));
        assert!(photo_lv.contains("Movie mode"));
        assert!(!photo_lv.contains("0xA004"));

        let no_card = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: true,
                live_view_selector: Some(1),
                has_storage: Some(false),
                movie_rec_prohibit: None,
            },
        );
        assert!(no_card.contains("no memory card"));

        let lv_zoom_prohibit = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: true,
                live_view_selector: Some(1),
                has_storage: Some(true),
                movie_rec_prohibit: Some(0x1000),
            },
        );
        assert!(lv_zoom_prohibit.contains("zoomed in"));

        let d850_prohibit_0x4000 = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: true,
                live_view_selector: Some(1),
                has_storage: Some(true),
                movie_rec_prohibit: Some(0x4000),
            },
        );
        assert!(d850_prohibit_0x4000.contains("0x4000"));
        assert!(!d850_prohibit_0x4000.contains("Switch the camera's Live View selector"));
        assert!(!d850_prohibit_0x4000.contains("0xA004"));

        let generic_invalid = describe_movie_error(
            true,
            &invalid_status,
            CameraActionContext {
                live_view_active: true,
                live_view_selector: None,
                has_storage: Some(true),
                movie_rec_prohibit: None,
            },
        );
        assert!(generic_invalid.contains("Movie mode"));
        assert!(!generic_invalid.contains("0xA004"));
        assert!(!generic_invalid.contains("PTP device returned"));
        assert!(!generic_invalid.contains("InvalidStatus"));

        let full_msg = describe_movie_error(true, &store_full, CameraActionContext::default());
        assert!(full_msg.contains("memory card is full"));

        let stop_inactive =
            describe_movie_error(false, &invalid_status, CameraActionContext::default());
        assert!(stop_inactive.contains("not currently active"));
    }

    #[test]
    fn describes_capture_errors_in_plain_language() {
        let access_denied = UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::ACCESS_DENIED));
        let out_of_focus = UsbError::Ptp(PtpError::DeviceResponse(nikon::OUT_OF_FOCUS));
        let timeout = UsbError::Timeout("capture_to_sdram timed out");

        let no_card = describe_capture_error(
            CaptureTarget::Card,
            &access_denied,
            CameraActionContext {
                live_view_active: true,
                has_storage: Some(false),
                ..CameraActionContext::default()
            },
        );
        assert!(no_card.contains("no memory card"));
        assert!(!no_card.contains("0x200F"));

        let card_lv = describe_capture_error(
            CaptureTarget::Card,
            &access_denied,
            CameraActionContext {
                live_view_active: true,
                has_storage: Some(true),
                ..CameraActionContext::default()
            },
        );
        assert!(card_lv.contains("stop Live View"));
        assert!(!card_lv.contains("PTP protocol error"));

        let af_fail = describe_capture_error(
            CaptureTarget::Ram,
            &out_of_focus,
            CameraActionContext::default(),
        );
        assert!(af_fail.contains("lock focus"));

        let ram_timeout = describe_capture_error(
            CaptureTarget::Ram,
            &timeout,
            CameraActionContext::default(),
        );
        assert!(ram_timeout.contains("timed out"));
    }

    #[test]
    fn composes_webcam_node_name_with_optional_v4l2_path() {
        assert_eq!(
            compose_webcam_node_name("camdriver.nikon_d850", None),
            "camdriver.nikon_d850"
        );
        assert_eq!(
            compose_webcam_node_name("camdriver.nikon_d850", Some("/dev/video0")),
            "camdriver.nikon_d850 / /dev/video0"
        );
    }
}
