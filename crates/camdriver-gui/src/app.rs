//! Studio GUI state reducer, Iced view composition, and screenshot verification hook.

use core::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::alignment::{Horizontal, Vertical};
use iced::widget::image::{self, Image};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{button, column, container, pick_list, row, rule, scrollable, space, text};
use iced::window::Screenshot;
use iced::{Alignment, ContentFit, Element, Length, Padding, Subscription, Task, window};
use ptp_core::{
    DataTypeCode, DevicePropCode, DevicePropDesc, LensDriveDirection, LiveViewHeaderInfo,
    LiveViewSize, PropAccess, PropForm, PropValue, format_prop_value, is_prop_value_writable,
    nikon,
};

use camdriver_usb::{CameraDescriptor, CameraSelector};

use crate::demo;
use crate::png;
use crate::theme::{self, ButtonTone};
use crate::worker::{
    CaptureItem, NoticeKind, StorageSummary, WebcamStatus, WorkerCmd, WorkerEvent, WorkerHandle,
    format_bytes,
};

const INSPECTOR_WIDTH: f32 = 340.0;
const SCROLLBAR_HIT_WIDTH: f32 = 14.0;
const SCROLLBAR_THUMB_WIDTH: f32 = 8.0;

/// Top-level messages driving the GUI reducer.
#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    RefreshCameras,
    SelectCamera(CameraOption),
    ToggleConnect,
    ToggleLiveView,
    SelectLvSize(LvSizeOption),
    ToggleWebcam,
    CaptureRam,
    CaptureCard,
    ToggleMovie,
    SetProp(DevicePropCode, PropOption),
    Autofocus,
    CancelAutofocus,
    ToggleContinuousAf,
    SelectFocusStep(FocusStep),
    DriveLens(LensDriveDirection, u16),
    RefreshStorage,
    DownloadCapture(u32, String),
    DismissNotice,
    FrameAllocated(Option<image::Allocation>),
    WindowIdResolved(Option<window::Id>),
    ScreenshotCaptured(Screenshot),
}

/// Camera dropdown option wrapping [`CameraDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraOption {
    pub index: usize,
    pub vendor_id: u16,
    pub product_id: u16,
    pub label: String,
    pub selector: CameraSelector,
}

impl CameraOption {
    /// Builds a dropdown entry from a discovered USB descriptor.
    #[must_use]
    pub fn from_descriptor(index: usize, desc: &CameraDescriptor) -> Self {
        let model = desc.product.as_deref().unwrap_or("PTP Camera");
        let mfg = desc.manufacturer.as_deref().unwrap_or("");
        let display_name = if !mfg.is_empty()
            && !model.to_ascii_lowercase().contains(&mfg.to_ascii_lowercase())
        {
            format!("{mfg} {model}")
        } else {
            model.to_owned()
        };
        let label = format!(
            "{display_name} ({:04x}:{:04x})",
            desc.vendor_id, desc.product_id
        );
        let selector = desc.serial_number.as_ref().map_or(
            CameraSelector::VidPid {
                vendor_id: desc.vendor_id,
                product_id: desc.product_id,
            },
            |serial| CameraSelector::Serial(serial.clone()),
        );
        Self {
            index,
            vendor_id: desc.vendor_id,
            product_id: desc.product_id,
            label,
            selector,
        }
    }
}

impl fmt::Display for CameraOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// Live View resolution preset option shown in the top bar dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LvSizeOption(pub LiveViewSize);

impl LvSizeOption {
    pub const ALL: [Self; 3] = [
        Self(LiveViewSize::Xga),
        Self(LiveViewSize::Vga),
        Self(LiveViewSize::Qvga),
    ];
}

impl fmt::Display for LvSizeOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            LiveViewSize::Xga => f.write_str("XGA 1024×680"),
            LiveViewSize::Vga => f.write_str("VGA 640×424"),
            LiveViewSize::Qvga => f.write_str("QVGA 320×212"),
        }
    }
}

/// Manual lens drive step size preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusStep {
    Fine = 100,
    Medium = 500,
    Coarse = 1500,
}

impl FocusStep {
    pub const ALL: [Self; 3] = [Self::Fine, Self::Medium, Self::Coarse];

    #[must_use]
    pub const fn amount(self) -> u16 {
        self as u16
    }
}

impl fmt::Display for FocusStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fine => f.write_str("Fine (100)"),
            Self::Medium => f.write_str("Med (500)"),
            Self::Coarse => f.write_str("Coarse (1500)"),
        }
    }
}

/// Formatted dropdown option backed by a typed [`PropValue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropOption {
    pub value: PropValue,
    pub label: String,
}

impl fmt::Display for PropOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// High-level session phase preventing invalid `live_view && !connected` states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPhase {
    Disconnected,
    Connected,
    LiveView,
}

/// High-level autofocus activity state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfActivity {
    Idle,
    Focusing,
}

/// Pure, testable application state decoupled from Iced rendering and USB I/O.
#[derive(Debug)]
pub struct AppState {
    pub demo_mode: bool,
    pub cameras: Vec<CameraOption>,
    pub selected_camera: Option<CameraOption>,
    pub phase: CameraPhase,
    pub model: String,
    pub manufacturer: String,
    pub firmware: String,
    pub serial: String,
    pub battery_percent: Option<u8>,
    pub lv_size: LvSizeOption,
    pub webcam: WebcamStatus,
    pub recording: bool,
    pub af_activity: AfActivity,
    pub continuous_af: bool,
    pub focus_step: FocusStep,
    pub props: Vec<DevicePropDesc>,
    pub storages: Vec<StorageSummary>,
    pub captures: Vec<CaptureItem>,
    pub frame_allocation: Option<image::Allocation>,
    pub frame_handle: Option<image::Handle>,
    pub frame_width: u32,
    pub frame_height: u32,
    pub fps: f32,
    pub header_info: Option<LiveViewHeaderInfo>,
    pub notice: Option<(NoticeKind, String)>,
    pub in_flight: usize,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            demo_mode: false,
            cameras: Vec::new(),
            selected_camera: None,
            phase: CameraPhase::Disconnected,
            model: String::new(),
            manufacturer: String::new(),
            firmware: String::new(),
            serial: String::new(),
            battery_percent: None,
            lv_size: LvSizeOption(LiveViewSize::Xga),
            webcam: WebcamStatus::off(),
            recording: false,
            af_activity: AfActivity::Idle,
            continuous_af: false,
            focus_step: FocusStep::Medium,
            props: Vec::new(),
            storages: Vec::new(),
            captures: Vec::new(),
            frame_allocation: None,
            frame_handle: None,
            frame_width: 0,
            frame_height: 0,
            fps: 0.0,
            header_info: None,
            notice: None,
            in_flight: 0,
        }
    }
}

impl AppState {
    /// Returns `true` when connected to a camera (idle or Live View).
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        !matches!(self.phase, CameraPhase::Disconnected)
    }

    /// Returns `true` when Live View streaming is active.
    #[must_use]
    pub const fn is_live_view_active(&self) -> bool {
        matches!(self.phase, CameraPhase::LiveView)
    }

    /// Initializes state populated with realistic Nikon `D850` demo data.
    #[must_use]
    pub fn demo() -> Self {
        let mut state = Self {
            demo_mode: true,
            ..Self::default()
        };
        let cam = demo::demo_camera();
        let opt = CameraOption::from_descriptor(0, &cam);
        state.selected_camera = Some(opt.clone());
        state.cameras.push(opt);

        let snap = demo::demo_snapshot();
        state.apply_worker_event(WorkerEvent::Connected(Box::new(snap)));
        state.phase = CameraPhase::LiveView;
        state.lv_size = LvSizeOption(demo::demo_lv_size());
        state.webcam = demo::demo_webcam_status();
        state.continuous_af = true;
        state.frame_width = demo::DEMO_WIDTH;
        state.frame_height = demo::DEMO_HEIGHT;
        state.fps = 29.4;
        state.header_info = Some(demo::demo_header());
        state.frame_handle = Some(image::Handle::from_rgba(
            demo::DEMO_WIDTH,
            demo::DEMO_HEIGHT,
            demo::demo_frame_rgba(),
        ));
        state.notice = Some(demo::demo_notice());
        state
    }

    /// Applies an event received from the background worker thread.
    pub fn apply_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Cameras(list) => {
                let prev_selector = self.selected_camera.as_ref().map(|c| c.selector.clone());
                self.cameras = list
                    .iter()
                    .enumerate()
                    .map(|(idx, d)| CameraOption::from_descriptor(idx, d))
                    .collect();
                self.selected_camera = prev_selector
                    .and_then(|sel| self.cameras.iter().find(|c| c.selector == sel).cloned())
                    .or_else(|| self.cameras.first().cloned());
            }
            WorkerEvent::Connected(snap) => {
                self.phase = CameraPhase::Connected;
                self.model = snap.model;
                self.manufacturer = snap.manufacturer;
                self.firmware = snap.firmware;
                self.serial = snap.serial;
                self.battery_percent = snap.battery_percent;
                self.props = snap.props;
                self.storages = snap.storages;
                self.captures = snap.captures;
            }
            WorkerEvent::Disconnected => {
                self.phase = CameraPhase::Disconnected;
                self.recording = false;
                self.af_activity = AfActivity::Idle;
                self.continuous_af = false;
                self.webcam = WebcamStatus::off();
                self.battery_percent = None;
                self.props.clear();
                self.storages.clear();
                self.captures.clear();
                self.frame_allocation = None;
                self.frame_handle = None;
                self.frame_width = 0;
                self.frame_height = 0;
                self.fps = 0.0;
                self.header_info = None;
            }
            WorkerEvent::LiveViewState { active, size } => {
                if self.is_connected() {
                    self.phase = if active {
                        CameraPhase::LiveView
                    } else {
                        CameraPhase::Connected
                    };
                }
                self.lv_size = LvSizeOption(size);
                if !active {
                    self.fps = 0.0;
                    self.header_info = None;
                }
            }
            WorkerEvent::WebcamStatus(status) => {
                self.webcam = status;
            }
            WorkerEvent::PropUpdated(desc) => {
                if let Some(existing) = self.props.iter_mut().find(|p| p.code == desc.code) {
                    *existing = desc;
                } else {
                    self.props.push(desc);
                }
            }
            WorkerEvent::BatteryUpdated(pct) => {
                self.battery_percent = Some(pct);
            }
            WorkerEvent::AutofocusActive(active) => {
                self.af_activity = if active {
                    AfActivity::Focusing
                } else {
                    AfActivity::Idle
                };
            }
            WorkerEvent::ContinuousAfState(enabled) => {
                self.continuous_af = enabled;
            }
            WorkerEvent::StorageUpdated { storages, captures } => {
                self.storages = storages;
                self.captures = captures;
            }
            WorkerEvent::CaptureSaved { label } => {
                self.notice = Some((NoticeKind::Success, label));
            }
            WorkerEvent::MovieState(recording) => {
                self.recording = recording;
            }
            WorkerEvent::Notice { kind, message } => {
                self.notice = Some((kind, message));
            }
            WorkerEvent::CommandFinished => {
                self.in_flight = self.in_flight.saturating_sub(1);
            }
        }
    }

    /// Reduces a GUI [`Message`] into state updates and an optional [`WorkerCmd`].
    pub fn reduce(&mut self, msg: &Message) -> Option<WorkerCmd> {
        match msg {
            Message::Tick
            | Message::FrameAllocated(_)
            | Message::WindowIdResolved(_)
            | Message::ScreenshotCaptured(_) => None,
            Message::RefreshCameras => (!self.demo_mode).then_some(WorkerCmd::RefreshCameras),
            Message::SelectCamera(opt) => {
                self.selected_camera = Some(opt.clone());
                None
            }
            Message::ToggleConnect | Message::ToggleLiveView | Message::SelectLvSize(_) | Message::ToggleWebcam => {
                self.reduce_session(msg)
            }
            Message::DismissNotice => {
                self.notice = None;
                None
            }
            other => self.reduce_control(other),
        }
    }

    fn reduce_session(&mut self, msg: &Message) -> Option<WorkerCmd> {
        match msg {
            Message::ToggleConnect => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Info,
                        "Demo mode simulates a connected Nikon D850".to_owned(),
                    ));
                    return None;
                }
                if self.is_connected() {
                    Some(WorkerCmd::Disconnect)
                } else {
                    let selector = self
                        .selected_camera
                        .as_ref()
                        .map_or(CameraSelector::First, |c| c.selector.clone());
                    Some(WorkerCmd::Connect(selector))
                }
            }
            Message::ToggleLiveView => {
                if self.demo_mode {
                    self.phase = if self.is_live_view_active() {
                        CameraPhase::Connected
                    } else {
                        CameraPhase::LiveView
                    };
                    return None;
                }
                if self.is_live_view_active() {
                    Some(WorkerCmd::StopLiveView)
                } else {
                    Some(WorkerCmd::StartLiveView(self.lv_size.0))
                }
            }
            Message::SelectLvSize(opt) => {
                self.lv_size = *opt;
                (!self.demo_mode && self.is_connected())
                    .then_some(WorkerCmd::SetLiveViewSize(opt.0))
            }
            Message::ToggleWebcam => {
                if self.demo_mode {
                    self.webcam.enabled = !self.webcam.enabled;
                    self.webcam.streaming = self.webcam.enabled;
                    return None;
                }
                Some(WorkerCmd::SetWebcamEnabled(!self.webcam.enabled))
            }
            _ => None,
        }
    }

    fn reduce_control(&mut self, msg: &Message) -> Option<WorkerCmd> {
        match msg {
            Message::CaptureRam => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        "Simulated capture saved to ~/Pictures/camdriver/DSC_4822.JPG".to_owned(),
                    ));
                    return None;
                }
                self.is_connected().then_some(WorkerCmd::CaptureRam)
            }
            Message::CaptureCard => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        "Simulated capture stored on XQD Slot 1".to_owned(),
                    ));
                    return None;
                }
                self.is_connected().then_some(WorkerCmd::CaptureCard)
            }
            Message::ToggleMovie => {
                if self.demo_mode {
                    self.recording = !self.recording;
                    return None;
                }
                self.is_connected()
                    .then_some(WorkerCmd::SetMovieRecording(!self.recording))
            }
            Message::SetProp(code, opt) => {
                if let Some(desc) = self.props.iter_mut().find(|p| p.code == *code) {
                    desc.current_value = opt.value.clone();
                }
                (!self.demo_mode && self.is_connected()).then(|| WorkerCmd::SetProperty {
                    code: *code,
                    value: opt.value.clone(),
                })
            }
            Message::Autofocus => {
                (!self.demo_mode && self.is_connected()).then_some(WorkerCmd::Autofocus)
            }
            Message::CancelAutofocus => {
                (!self.demo_mode && self.is_connected()).then_some(WorkerCmd::CancelAutofocus)
            }
            Message::ToggleContinuousAf => {
                if self.demo_mode {
                    self.continuous_af = !self.continuous_af;
                    return None;
                }
                self.is_connected()
                    .then_some(WorkerCmd::SetContinuousAf(!self.continuous_af))
            }
            Message::SelectFocusStep(step) => {
                self.focus_step = *step;
                None
            }
            Message::DriveLens(direction, step) => {
                (!self.demo_mode && self.is_connected()).then_some(WorkerCmd::DriveLens {
                    direction: *direction,
                    step: *step,
                })
            }
            Message::RefreshStorage => {
                (!self.demo_mode && self.is_connected()).then_some(WorkerCmd::RefreshStorage)
            }
            Message::DownloadCapture(handle, filename) => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        format!("Simulated download: {filename}"),
                    ));
                    return None;
                }
                self.is_connected().then(|| WorkerCmd::DownloadObject {
                    handle: *handle,
                    filename: filename.clone(),
                })
            }
            _ => None,
        }
    }

    fn prop_desc(&self, code: DevicePropCode) -> Option<&DevicePropDesc> {
        self.props.iter().find(|p| p.code == code)
    }

    fn model_chip_text(&self) -> String {
        if !self.is_connected() {
            return "No Camera".to_owned();
        }
        let mut parts = Vec::with_capacity(3);
        let name = if self.manufacturer.trim().is_empty()
            || self
                .model
                .to_ascii_lowercase()
                .contains(&self.manufacturer.to_ascii_lowercase())
        {
            self.model.trim().to_owned()
        } else {
            format!("{} {}", self.manufacturer.trim(), self.model.trim())
        };
        parts.push(name);
        if !self.firmware.trim().is_empty() {
            parts.push(self.firmware.trim().to_owned());
        }
        if let Some(pct) = self.battery_percent {
            parts.push(format!("{pct}%"));
        }
        parts.join(" · ")
    }
}

/// Top-level Iced application state.
pub struct App {
    pub state: AppState,
    worker: Option<WorkerHandle>,
    drain_buf: Vec<WorkerEvent>,
    frame_upload_in_flight: bool,
    live_frames_presented: u64,
    boot_instant: Instant,
    screenshot_path: Option<PathBuf>,
    screenshot_frames_waited: u8,
    screenshot_requested: bool,
}

impl App {
    /// Creates the application, auto-connecting and starting XGA Live View unless `--demo` is set.
    pub fn boot(demo_mode: bool, screenshot_path: Option<PathBuf>) -> (Self, Task<Message>) {
        let now = Instant::now();
        if demo_mode {
            let state = AppState::demo();
            let (init_task, uploading) = match state.frame_handle.clone() {
                Some(handle) => (
                    image::allocate(handle).map(|res| Message::FrameAllocated(res.ok())),
                    true,
                ),
                None => (Task::none(), false),
            };
            return (
                Self {
                    state,
                    worker: None,
                    drain_buf: Vec::new(),
                    frame_upload_in_flight: uploading,
                    live_frames_presented: 0,
                    boot_instant: now,
                    screenshot_path,
                    screenshot_frames_waited: 0,
                    screenshot_requested: false,
                },
                init_task,
            );
        }

        let mut state = AppState::default();
        let worker = match WorkerHandle::spawn() {
            Ok(w) => {
                if w.send(WorkerCmd::Bootstrap) {
                    state.in_flight = state.in_flight.saturating_add(1);
                }
                Some(w)
            }
            Err(err) => {
                state.notice = Some((
                    NoticeKind::Error,
                    format!("Failed to start camera worker: {err}"),
                ));
                None
            }
        };

        (
            Self {
                state,
                worker,
                drain_buf: Vec::new(),
                frame_upload_in_flight: false,
                live_frames_presented: 0,
                boot_instant: now,
                screenshot_path,
                screenshot_frames_waited: 0,
                screenshot_requested: false,
            },
            Task::none(),
        )
    }

    fn maybe_start_frame_upload(&mut self) -> Task<Message> {
        if self.frame_upload_in_flight {
            return Task::none();
        }
        let Some(worker) = self.worker.as_ref() else {
            return Task::none();
        };
        let Some(frame) = worker.take_latest_frame() else {
            return Task::none();
        };

        self.state.frame_width = frame.width;
        self.state.frame_height = frame.height;
        self.state.fps = frame.fps;
        self.state.header_info = frame.header;
        self.frame_upload_in_flight = true;

        let handle = image::Handle::from_rgba(frame.width, frame.height, frame.rgba);
        image::allocate(handle).map(|res| Message::FrameAllocated(res.ok()))
    }

    /// Handles application messages and drains worker events.
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                if let Some(worker) = self.worker.as_ref() {
                    worker.try_drain(&mut self.drain_buf);
                    for evt in self.drain_buf.drain(..) {
                        self.state.apply_worker_event(evt);
                    }
                }
                let upload_task = self.maybe_start_frame_upload();
                if self.screenshot_path.is_some() && !self.screenshot_requested {
                    self.screenshot_frames_waited = self.screenshot_frames_waited.saturating_add(1);
                    let ready = if self.state.demo_mode {
                        self.state.frame_allocation.is_some() && self.screenshot_frames_waited >= 2
                    } else {
                        (self.live_frames_presented >= 8 && self.state.frame_allocation.is_some())
                            || self.boot_instant.elapsed() >= Duration::from_secs(8)
                    };
                    if ready {
                        self.screenshot_requested = true;
                        return Task::batch([
                            upload_task,
                            window::oldest().map(Message::WindowIdResolved),
                        ]);
                    }
                }
                upload_task
            }
            Message::FrameAllocated(maybe_alloc) => {
                self.frame_upload_in_flight = false;
                if let Some(alloc) = maybe_alloc {
                    self.state.frame_handle = Some(alloc.handle().clone());
                    self.state.frame_allocation = Some(alloc);
                    self.live_frames_presented = self.live_frames_presented.saturating_add(1);
                }
                self.maybe_start_frame_upload()
            }
            Message::WindowIdResolved(Some(id)) => {
                window::screenshot(id).map(Message::ScreenshotCaptured)
            }
            Message::WindowIdResolved(None) => Task::none(),
            Message::ScreenshotCaptured(shot) => {
                if let Some(path) = self.screenshot_path.take()
                    && let Err(err) = write_screenshot(&path, &shot)
                {
                    eprintln!("screenshot error: {err}");
                    std::process::exit(1);
                }
                window::oldest().then(|maybe_id| match maybe_id {
                    Some(id) => window::close(id),
                    None => Task::none(),
                })
            }
            other => {
                if let Some(cmd) = self.state.reduce(&other)
                    && let Some(worker) = self.worker.as_ref()
                    && worker.send(cmd)
                {
                    self.state.in_flight = self.state.in_flight.saturating_add(1);
                }
                Task::none()
            }
        }
    }

    /// Subscribes to display frames only while streaming, awaiting worker replies, or capturing a screenshot.
    pub fn subscription(&self) -> Subscription<Message> {
        let needs_ticks = self.state.is_live_view_active()
            || self.state.in_flight > 0
            || self.state.webcam.enabled
            || self.screenshot_path.is_some();
        if needs_ticks {
            window::frames().map(|_| Message::Tick)
        } else {
            Subscription::none()
        }
    }

    /// Renders the complete studio interface.
    #[must_use]
    pub fn view(&self) -> Element<'_, Message> {
        let top_bar = view_top_bar(&self.state);
        let stage = view_stage(&self.state);
        let inspector = view_inspector(&self.state);

        let body = row![
            stage,
            rule::vertical(1).style(theme::hairline_rule),
            inspector,
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        column![
            top_bar,
            rule::horizontal(1).style(theme::hairline_rule),
            body,
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn write_screenshot(path: &std::path::Path, shot: &Screenshot) -> Result<(), String> {
    let encoded = png::encode_rgba_png(shot.size.width, shot.size.height, &shot.rgba)
        .map_err(|err| err.to_string())?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(path, encoded).map_err(|err| err.to_string())
}

fn studio_button<'a>(
    label: impl Into<String>,
    tone: ButtonTone,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let mut btn = button(text(label.into()).size(theme::FONT_SM))
        .padding([6, 10])
        .style(theme::button_style(tone));
    if let Some(msg) = on_press {
        btn = btn.on_press(msg);
    }
    theme::arrow_cursor(btn)
}

fn view_top_bar(state: &AppState) -> Element<'_, Message> {
    let connected = state.is_connected();
    let cam_picker = theme::arrow_cursor(
        pick_list(
            state.cameras.as_slice(),
            state.selected_camera.as_ref(),
            Message::SelectCamera,
        )
        .placeholder("Select camera")
        .text_size(theme::FONT_SM)
        .padding([6, 10])
        .width(Length::Fixed(218.0))
        .style(theme::pick_list_style)
        .menu_style(theme::menu_style),
    );

    let connect_btn = if connected {
        studio_button("Disconnect", ButtonTone::Neutral, Some(Message::ToggleConnect))
    } else {
        studio_button("Connect", ButtonTone::Primary, Some(Message::ToggleConnect))
    };

    let (chip_bg, chip_border, chip_text) = if connected {
        (theme::BG_ELEVATED, theme::BORDER_SUBTLE, theme::TEXT_PRIMARY)
    } else {
        (theme::BG_SURFACE, theme::BORDER_SUBTLE, theme::TEXT_MUTED)
    };
    let model_chip = container(text(state.model_chip_text()).size(theme::FONT_SM).color(chip_text))
        .padding([5, 10])
        .style(theme::chip_style(chip_bg, chip_border));

    let bar_row = row![
        cam_picker,
        studio_button("Refresh", ButtonTone::Neutral, Some(Message::RefreshCameras)),
        connect_btn,
        model_chip,
        space::horizontal(),
        view_top_bar_actions(state, connected),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center);

    container(bar_row)
        .width(Length::Fill)
        .padding(Padding {
            top: theme::SPACE_3,
            right: theme::SPACE_4,
            bottom: theme::SPACE_3,
            left: theme::SPACE_4,
        })
        .style(theme::surface_bar)
        .into()
}

fn view_top_bar_actions(state: &AppState, connected: bool) -> Element<'_, Message> {
    let lv_active = state.is_live_view_active();
    let lv_tone = if lv_active {
        ButtonTone::LiveActive
    } else {
        ButtonTone::Neutral
    };
    let lv_label = if lv_active { "Live View On" } else { "Live View" };

    let lv_size_picker = theme::arrow_cursor(
        pick_list(
            LvSizeOption::ALL.as_slice(),
            Some(state.lv_size),
            Message::SelectLvSize,
        )
        .text_size(theme::FONT_SM)
        .padding([6, 10])
        .width(Length::Fixed(122.0))
        .style(theme::pick_list_style)
        .menu_style(theme::menu_style),
    );

    let pw_tone = if state.webcam.enabled {
        ButtonTone::WebcamActive
    } else {
        ButtonTone::Neutral
    };
    let pw_label = if state.webcam.streaming {
        "Webcam Live"
    } else if state.webcam.enabled {
        "Webcam Idle"
    } else {
        "PW Webcam"
    };

    let rec_tone = if state.recording {
        ButtonTone::RecordActive
    } else {
        ButtonTone::Neutral
    };
    let rec_label = if state.recording { "Stop Rec" } else { "Record" };

    row![
        studio_button(lv_label, lv_tone, connected.then_some(Message::ToggleLiveView)),
        lv_size_picker,
        studio_button(pw_label, pw_tone, connected.then_some(Message::ToggleWebcam)),
        studio_button("Capture RAM", ButtonTone::Neutral, connected.then_some(Message::CaptureRam)),
        studio_button("Capture Card", ButtonTone::Neutral, connected.then_some(Message::CaptureCard)),
        studio_button(rec_label, rec_tone, connected.then_some(Message::ToggleMovie)),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

fn view_stage(state: &AppState) -> Element<'_, Message> {
    let active_handle = state
        .frame_allocation
        .as_ref()
        .map(image::Allocation::handle)
        .or(state.frame_handle.as_ref());

    let viewport_content: Element<'_, Message> = if let Some(handle) = active_handle {
        let img = Image::new(handle.clone())
            .content_fit(ContentFit::Contain)
            .expand(true);

        container(img)
            .padding(1)
            .style(theme::viewfinder_frame)
            .into()
    } else {
        let title = if state.is_connected() {
            "Live View is paused"
        } else {
            "No camera connected"
        };
        let hint = if state.is_connected() {
            "Select Live View or PW Webcam in the top bar to begin streaming."
        } else {
            "Connect a USB PTP camera and select Connect, or launch with --demo."
        };
        container(
            column![
                text(title)
                    .size(theme::FONT_XL)
                    .color(theme::TEXT_PRIMARY)
                    .line_height(1.15),
                text(hint).size(theme::FONT_MD).color(theme::TEXT_SECONDARY),
            ]
            .spacing(theme::SPACE_2)
            .align_x(Alignment::Start),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(theme::SPACE_6)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .style(theme::viewfinder_frame)
        .into()
    };

    let mut stage_col = column![
        container(viewport_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(theme::SPACE_4)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .style(theme::canvas_stage),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    if let Some((kind, message)) = state.notice.as_ref() {
        stage_col = stage_col.push(view_notice_banner(*kind, message));
    }

    stage_col = stage_col
        .push(rule::horizontal(1).style(theme::hairline_rule))
        .push(view_telemetry_bar(state));

    stage_col.into()
}

fn view_notice_banner(kind: NoticeKind, message: &str) -> Element<'_, Message> {
    let (bg, border, fg) = match kind {
        NoticeKind::Info => (
            theme::ACCENT_WEBCAM_BG,
            theme::ACCENT_WEBCAM_BORDER,
            theme::ACCENT_WEBCAM_TEXT,
        ),
        NoticeKind::Success => (
            theme::ACCENT_LIVE_BG,
            theme::ACCENT_LIVE_BORDER,
            theme::ACCENT_LIVE_TEXT,
        ),
        NoticeKind::Warning => (
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        ),
        NoticeKind::Error => (
            theme::ACCENT_REC_BG,
            theme::ACCENT_REC_BORDER,
            theme::ACCENT_REC_TEXT,
        ),
    };

    let dismiss = theme::arrow_cursor(
        button(text("Dismiss").size(theme::FONT_XS).color(fg))
            .padding([3, 8])
            .style(theme::button_style(ButtonTone::Subtle))
            .on_press(Message::DismissNotice),
    );

    let bar = container(
        row![
            text(message.to_owned()).size(theme::FONT_SM).color(fg),
            space::horizontal(),
            dismiss,
        ]
        .align_y(Alignment::Center)
        .spacing(theme::SPACE_3),
    )
    .width(Length::Fill)
    .padding([6, 12])
    .style(theme::chip_style(bg, border));

    container(bar)
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: theme::SPACE_4,
            bottom: theme::SPACE_3,
            left: theme::SPACE_4,
        })
        .style(theme::canvas_stage)
        .into()
}

fn focus_badge(state: &AppState) -> (&'static str, iced::Color, iced::Color, iced::Color) {
    if state.af_activity == AfActivity::Focusing {
        return (
            "Focusing…",
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        );
    }
    match state.header_info.map(|h| h.focus_state) {
        Some(2) => (
            "AF Locked",
            theme::ACCENT_LIVE_BG,
            theme::ACCENT_LIVE_BORDER,
            theme::ACCENT_LIVE_TEXT,
        ),
        Some(1) => (
            "Searching",
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        ),
        _ => (
            "MF / Idle",
            theme::BG_ELEVATED,
            theme::BORDER_SUBTLE,
            theme::TEXT_MUTED,
        ),
    }
}

fn view_telemetry_bar(state: &AppState) -> Element<'_, Message> {
    let res_text = if state.frame_width > 0 && state.frame_height > 0 {
        format!("{}×{}", state.frame_width, state.frame_height)
    } else {
        "—".to_owned()
    };

    let fps_text = if state.is_live_view_active() && state.fps > 0.0 {
        format!("{:.1} fps", state.fps)
    } else {
        "0.0 fps".to_owned()
    };

    let (focus_label, focus_bg, focus_border, focus_text) = focus_badge(state);

    let af_coords_text = state.header_info.map_or_else(
        || "AF —".to_owned(),
        |h| {
            format!(
                "AF {}, {}  ({}×{})",
                h.af_center_x, h.af_center_y, h.af_width, h.af_height
            )
        },
    );

    let (pw_text, pw_bg, pw_border, pw_color) = if state.webcam.streaming {
        (
            format!(
                "PipeWire Streaming · {} · {} frames",
                state.webcam.format_name,
                format_count(state.webcam.frames_delivered)
            ),
            theme::ACCENT_WEBCAM_BG,
            theme::ACCENT_WEBCAM_BORDER,
            theme::ACCENT_WEBCAM_TEXT,
        )
    } else if state.webcam.enabled {
        (
            "PipeWire Idle · waiting for consumer".to_owned(),
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        )
    } else {
        (
            "PipeWire Off".to_owned(),
            theme::BG_ELEVATED,
            theme::BORDER_SUBTLE,
            theme::TEXT_MUTED,
        )
    };

    let telemetry = row![
        text(res_text)
            .size(theme::FONT_SM)
            .color(theme::TEXT_PRIMARY),
        text(fps_text)
            .size(theme::FONT_SM)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(64.0))
            .align_x(Horizontal::Right),
        container(text(focus_label).size(theme::FONT_XS).color(focus_text))
            .padding([3, 8])
            .style(theme::chip_style(focus_bg, focus_border)),
        text(af_coords_text)
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY),
        space::horizontal(),
        container(text(pw_text).size(theme::FONT_XS).color(pw_color))
            .padding([3, 8])
            .style(theme::chip_style(pw_bg, pw_border)),
    ]
    .spacing(theme::SPACE_3)
    .align_y(Alignment::Center);

    container(telemetry)
        .width(Length::Fill)
        .padding([8, 16])
        .style(theme::surface_bar)
        .into()
}

fn view_inspector(state: &AppState) -> Element<'_, Message> {
    let exposure_section = view_exposure_section(state);
    let lens_section = view_lens_section(state);
    let storage_section = view_storage_section(state);

    let content = column![
        exposure_section,
        rule::horizontal(1).style(theme::hairline_rule),
        lens_section,
        rule::horizontal(1).style(theme::hairline_rule),
        storage_section,
    ]
    .spacing(theme::SPACE_4)
    .padding(Padding {
        top: theme::SPACE_4,
        right: theme::SPACE_4 + SCROLLBAR_HIT_WIDTH,
        bottom: theme::SPACE_4,
        left: theme::SPACE_4,
    })
    .width(Length::Fill);

    let scroll = scrollable(content)
        .direction(Direction::Vertical(
            Scrollbar::new()
                .width(SCROLLBAR_HIT_WIDTH)
                .scroller_width(SCROLLBAR_THUMB_WIDTH)
                .margin(0)
                .spacing(0),
        ))
        .style(theme::scrollable_style)
        .width(Length::Fill)
        .height(Length::Fill);

    container(scroll)
        .width(Length::Fixed(INSPECTOR_WIDTH))
        .height(Length::Fill)
        .style(theme::surface_bar)
        .into()
}

fn section_header(title: &'static str) -> Element<'static, Message> {
    text(title)
        .size(theme::FONT_XS)
        .color(theme::TEXT_MUTED)
        .line_height(1.15)
        .into()
}

fn view_exposure_section(state: &AppState) -> Element<'_, Message> {
    const FIELDS: [(&str, DevicePropCode); 7] = [
        ("ISO", DevicePropCode::EXPOSURE_INDEX),
        ("Shutter", DevicePropCode::EXPOSURE_TIME),
        ("Aperture", DevicePropCode::F_NUMBER),
        ("Exp Comp", DevicePropCode::EXPOSURE_BIAS_COMPENSATION),
        ("Program", DevicePropCode::EXPOSURE_PROGRAM_MODE),
        ("White Balance", DevicePropCode::WHITE_BALANCE),
        ("Metering", DevicePropCode::EXPOSURE_METERING_MODE),
    ];

    let mut col = column![section_header("EXPOSURE & COLOR")].spacing(theme::SPACE_2);

    for (label, code) in FIELDS {
        col = col.push(view_prop_row(state, label, code));
    }

    col.into()
}

fn view_prop_row<'a>(state: &'a AppState, label: &'static str, code: DevicePropCode) -> Element<'a, Message> {
    let control: Element<'a, Message> = if let Some(desc) = state.prop_desc(code) {
        let current = PropOption {
            value: desc.current_value.clone(),
            label: format_prop_value(code, &desc.current_value),
        };
        let options = build_prop_options(desc);
        if desc.access == PropAccess::ReadWrite
            && !options.is_empty()
            && is_prop_value_writable(code, &desc.current_value)
        {
            theme::arrow_cursor(
                pick_list(options, Some(current), move |opt| Message::SetProp(code, opt))
                    .text_size(theme::FONT_SM)
                    .padding([5, 10])
                    .width(Length::Fill)
                    .style(theme::pick_list_style)
                    .menu_style(theme::menu_style),
            )
        } else {
            container(
                text(current.label)
                    .size(theme::FONT_SM)
                    .color(theme::TEXT_PRIMARY),
            )
            .width(Length::Fill)
            .padding([5, 10])
            .style(theme::chip_style(theme::BG_ELEVATED, theme::BORDER_SUBTLE))
            .into()
        }
    } else {
        container(text("—").size(theme::FONT_SM).color(theme::TEXT_MUTED))
            .width(Length::Fill)
            .padding([5, 10])
            .style(theme::chip_style(theme::BG_SURFACE, theme::BORDER_SUBTLE))
            .into()
    };

    row![
        text(label)
            .size(theme::FONT_SM)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(96.0))
            .align_x(Horizontal::Right),
        control,
    ]
    .spacing(theme::SPACE_3)
    .align_y(Alignment::Center)
    .into()
}

fn build_prop_options(desc: &DevicePropDesc) -> Vec<PropOption> {
    match &desc.form {
        PropForm::Enum(items) => items
            .iter()
            .filter(|val| is_prop_value_writable(desc.code, val))
            .map(|val| PropOption {
                value: val.clone(),
                label: format_prop_value(desc.code, val),
            })
            .collect(),
        PropForm::Range { min, max, step } => {
            expand_range_options(desc.code, desc.data_type, min, max, step, 32)
        }
        PropForm::None => Vec::new(),
    }
}

fn expand_range_options(
    code: DevicePropCode,
    data_type: DataTypeCode,
    min: &PropValue,
    max: &PropValue,
    step: &PropValue,
    max_items: usize,
) -> Vec<PropOption> {
    let as_i64 = |val: &PropValue| -> Option<i64> {
        match *val {
            PropValue::Int8(v) => Some(i64::from(v)),
            PropValue::UInt8(v) => Some(i64::from(v)),
            PropValue::Int16(v) => Some(i64::from(v)),
            PropValue::UInt16(v) => Some(i64::from(v)),
            PropValue::Int32(v) => Some(i64::from(v)),
            PropValue::UInt32(v) => Some(i64::from(v)),
            PropValue::Int64(v) => Some(v),
            PropValue::UInt64(v) => i64::try_from(v).ok(),
            _ => None,
        }
    };
    let (Some(start), Some(end), Some(stride)) = (as_i64(min), as_i64(max), as_i64(step)) else {
        return Vec::new();
    };
    if stride <= 0 || end < start {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = start;
    while cur <= end && out.len() < max_items {
        let value = match data_type {
            DataTypeCode::INT8 => i8::try_from(cur).ok().map(PropValue::Int8),
            DataTypeCode::UINT8 => u8::try_from(cur).ok().map(PropValue::UInt8),
            DataTypeCode::INT16 => i16::try_from(cur).ok().map(PropValue::Int16),
            DataTypeCode::UINT16 => u16::try_from(cur).ok().map(PropValue::UInt16),
            DataTypeCode::INT32 => i32::try_from(cur).ok().map(PropValue::Int32),
            DataTypeCode::UINT32 => u32::try_from(cur).ok().map(PropValue::UInt32),
            _ => None,
        };
        let Some(value) = value else {
            return Vec::new();
        };
        if is_prop_value_writable(code, &value) {
            let label = format_prop_value(code, &value);
            out.push(PropOption { value, label });
        }
        let Some(next) = cur.checked_add(stride) else {
            break;
        };
        cur = next;
    }
    out
}

fn view_lens_section(state: &AppState) -> Element<'_, Message> {
    let connected = state.is_connected();
    let caf_btn = wide_button(
        if state.continuous_af {
            "Continuous AF On"
        } else {
            "Continuous AF"
        },
        if state.continuous_af {
            ButtonTone::LiveActive
        } else {
            ButtonTone::Neutral
        },
        theme::FONT_SM,
        [6, 10],
        connected.then_some(Message::ToggleContinuousAf),
    );
    let af_btn = wide_button(
        if state.af_activity == AfActivity::Focusing {
            "Focusing…"
        } else {
            "Autofocus"
        },
        ButtonTone::Primary,
        theme::FONT_SM,
        [6, 10],
        connected.then_some(Message::Autofocus),
    );
    let cancel_af_btn = wide_button(
        "Cancel AF",
        ButtonTone::Neutral,
        theme::FONT_SM,
        [6, 10],
        connected.then_some(Message::CancelAutofocus),
    );

    let step_picker = theme::arrow_cursor(
        pick_list(
            FocusStep::ALL.as_slice(),
            Some(state.focus_step),
            Message::SelectFocusStep,
        )
        .text_size(theme::FONT_SM)
        .padding([5, 10])
        .width(Length::Fill)
        .style(theme::pick_list_style)
        .menu_style(theme::menu_style),
    );

    let fine = state.focus_step.amount();
    let coarse = fine.saturating_mul(3);

    let stepper_row = row![
        drive_button("<< Near", LensDriveDirection::Closer, coarse, connected),
        drive_button("< Near", LensDriveDirection::Closer, fine, connected),
        drive_button("Far >", LensDriveDirection::Farther, fine, connected),
        drive_button("Far >>", LensDriveDirection::Farther, coarse, connected),
    ]
    .spacing(theme::SPACE_1)
    .width(Length::Fill);

    column![
        section_header("LENS & FOCUS"),
        caf_btn,
        row![af_btn, cancel_af_btn]
            .spacing(theme::SPACE_2)
            .width(Length::Fill),
        view_prop_row(state, "LV AF Mode", nikon::LIVE_VIEW_AF_FOCUS),
        view_prop_row(state, "LV AF Area", nikon::LIVE_VIEW_AF_AREA),
        row![
            text("Step Size")
                .size(theme::FONT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(96.0))
                .align_x(Horizontal::Right),
            step_picker,
        ]
        .spacing(theme::SPACE_3)
        .align_y(Alignment::Center),
        stepper_row,
    ]
    .spacing(theme::SPACE_2)
    .into()
}

fn wide_button<'a>(
    label: &'static str,
    tone: ButtonTone,
    text_size: f32,
    pad: [u16; 2],
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let mut btn = button(
        text(label)
            .size(text_size)
            .width(Length::Fill)
            .align_x(Horizontal::Center),
    )
    .width(Length::Fill)
    .padding(pad)
    .style(theme::button_style(tone));
    if let Some(msg) = on_press {
        btn = btn.on_press(msg);
    }
    theme::arrow_cursor(btn)
}

fn drive_button<'a>(
    label: &'static str,
    direction: LensDriveDirection,
    step: u16,
    enabled: bool,
) -> Element<'a, Message> {
    wide_button(
        label,
        ButtonTone::Neutral,
        theme::FONT_XS,
        [6, 4],
        enabled.then_some(Message::DriveLens(direction, step)),
    )
}

fn view_storage_section(state: &AppState) -> Element<'_, Message> {
    let connected = state.is_connected();
    let header = row![
        section_header("STORAGE & CAPTURES"),
        space::horizontal(),
        theme::arrow_cursor(
            button(
                text("Refresh")
                    .size(theme::FONT_XS)
                    .color(theme::TEXT_SECONDARY)
            )
            .padding([3, 8])
            .style(theme::button_style(ButtonTone::Subtle))
            .on_press_maybe(connected.then_some(Message::RefreshStorage)),
        ),
    ]
    .align_y(Alignment::Center);

    let mut col = column![header].spacing(theme::SPACE_2);

    if state.storages.is_empty() {
        col = col.push(
            text(if connected {
                "No storage media reported"
            } else {
                "Connect a camera to inspect storage"
            })
            .size(theme::FONT_SM)
            .color(theme::TEXT_MUTED),
        );
    } else {
        for storage in &state.storages {
            col = col.push(view_storage_row(storage));
        }
    }

    if !state.captures.is_empty() {
        col = col
            .push(space::vertical().height(theme::SPACE_2))
            .push(text("RECENT OBJECTS").size(theme::FONT_XS).color(theme::TEXT_MUTED));
        for item in &state.captures {
            col = col.push(view_capture_row(item));
        }
    }

    col.into()
}

fn view_storage_row(storage: &StorageSummary) -> Element<'_, Message> {
    let used_fraction = storage_used_fraction(storage);
    let free_str = usize::try_from(storage.free_bytes).map_or_else(
        |_| format!("{} shots", storage.free_images),
        format_bytes,
    );
    let max_str = usize::try_from(storage.max_capacity_bytes)
        .map_or_else(|_| "—".to_owned(), format_bytes);
    let meta = format!(
        "{free_str} free / {max_str} · {} shots",
        format_count(u64::from(storage.free_images))
    );

    let used_units = used_percent_units(used_fraction);
    let remain_units = 100u16.saturating_sub(used_units).max(1);
    let bar = container(
        row![
            container(space::horizontal())
                .width(Length::FillPortion(used_units.max(1)))
                .height(Length::Fixed(4.0))
                .style(theme::bar_fill(theme::ACCENT_PRIMARY_BORDER)),
            container(space::horizontal())
                .width(Length::FillPortion(remain_units))
                .height(Length::Fixed(4.0)),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(4.0))
    .style(theme::bar_track);

    column![
        row![
            text(storage.label.clone())
                .size(theme::FONT_SM)
                .color(theme::TEXT_PRIMARY),
            space::horizontal(),
            text(meta)
                .size(theme::FONT_XS)
                .color(theme::TEXT_SECONDARY)
                .align_x(Horizontal::Right),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
        bar,
    ]
    .spacing(theme::SPACE_1)
    .into()
}

fn view_capture_row(item: &CaptureItem) -> Element<'_, Message> {
    let size_label = format_bytes(item.size_bytes as usize);
    let dims_label = if item.width > 0 && item.height > 0 {
        format!("{}×{}", item.width, item.height)
    } else {
        item.format.standard_name().unwrap_or("File").to_owned()
    };

    let save_btn = theme::arrow_cursor(
        button(text("Save").size(theme::FONT_XS))
            .padding([4, 8])
            .style(theme::button_style(ButtonTone::Neutral))
            .on_press(Message::DownloadCapture(item.handle, item.filename.clone())),
    );

    row![
        column![
            text(item.filename.clone())
                .size(theme::FONT_SM)
                .color(theme::TEXT_PRIMARY),
            text(dims_label)
                .size(theme::FONT_XS)
                .color(theme::TEXT_MUTED),
        ]
        .spacing(1)
        .width(Length::Fill),
        text(size_label)
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY)
            .align_x(Horizontal::Right),
        save_btn,
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

fn storage_used_fraction(storage: &StorageSummary) -> f32 {
    if storage.max_capacity_bytes == 0 {
        return 0.0;
    }
    let used = storage.max_capacity_bytes.saturating_sub(storage.free_bytes);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let frac = (used as f64 / storage.max_capacity_bytes as f64) as f32;
    frac.clamp(0.0, 1.0)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn used_percent_units(frac: f32) -> u16 {
    (frac.clamp(0.0, 1.0) * 100.0).round() as u16
}

fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn demo_state_initializes_with_full_frame_and_props() {
        let state = AppState::demo();
        assert!(state.is_connected());
        assert!(state.is_live_view_active());
        assert!(state.webcam.enabled);
        assert!(state.webcam.streaming);
        assert_eq!(state.frame_width, demo::DEMO_WIDTH);
        assert_eq!(state.frame_height, demo::DEMO_HEIGHT);
        assert_eq!(state.props.len(), 10);
        assert_eq!(state.storages.len(), 2);
        assert_eq!(state.captures.len(), 4);
        assert_eq!(state.model_chip_text(), "Nikon D850 · V1.31 · 84%");
        assert!(state.continuous_af);
    }

    #[test]
    fn reducer_emits_expected_worker_commands_and_updates_state() {
        let mut state = AppState::default();
        assert_eq!(
            state.reduce(&Message::RefreshCameras),
            Some(WorkerCmd::RefreshCameras)
        );
        assert_eq!(
            state.reduce(&Message::ToggleConnect),
            Some(WorkerCmd::Connect(CameraSelector::First))
        );

        state.apply_worker_event(WorkerEvent::Connected(Box::new(demo::demo_snapshot())));
        assert!(state.is_connected());
        assert_eq!(state.battery_percent, Some(84));

        assert_eq!(
            state.reduce(&Message::ToggleLiveView),
            Some(WorkerCmd::StartLiveView(LiveViewSize::Xga))
        );
        state.apply_worker_event(WorkerEvent::LiveViewState {
            active: true,
            size: LiveViewSize::Vga,
        });
        assert!(state.is_live_view_active());
        assert_eq!(state.lv_size, LvSizeOption(LiveViewSize::Vga));

        assert_eq!(
            state.reduce(&Message::ToggleWebcam),
            Some(WorkerCmd::SetWebcamEnabled(true))
        );

        let iso_opt = PropOption {
            value: PropValue::UInt16(1600),
            label: "ISO 1600".to_owned(),
        };
        assert_eq!(
            state.reduce(&Message::SetProp(DevicePropCode::EXPOSURE_INDEX, iso_opt)),
            Some(WorkerCmd::SetProperty {
                code: DevicePropCode::EXPOSURE_INDEX,
                value: PropValue::UInt16(1600),
            })
        );
        assert_eq!(
            state
                .prop_desc(DevicePropCode::EXPOSURE_INDEX)
                .unwrap()
                .current_value,
            PropValue::UInt16(1600)
        );

        assert_eq!(
            state.reduce(&Message::DriveLens(LensDriveDirection::Closer, 100)),
            Some(WorkerCmd::DriveLens {
                direction: LensDriveDirection::Closer,
                step: 100,
            })
        );

        state.apply_worker_event(WorkerEvent::Disconnected);
        assert!(!state.is_connected());
        assert!(!state.is_live_view_active());
        assert_eq!(state.props, [] as [DevicePropDesc; 0]);
        assert_eq!(state.captures, [] as [CaptureItem; 0]);
    }

    #[test]
    fn formats_counts_and_storage_fraction() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1428), "1,428");
        assert_eq!(format_count(1_234_567), "1,234,567");

        let storage = StorageSummary {
            storage_id: 1,
            label: "XQD".to_owned(),
            max_capacity_bytes: 100,
            free_bytes: 25,
            free_images: 10,
        };
        assert!((storage_used_fraction(&storage) - 0.75).abs() < 0.001);
        assert_eq!(used_percent_units(0.75), 75);
    }

    #[test]
    fn filters_non_writable_mf_fixed_option_and_rolls_back_rejected_prop() {
        let lv_af_desc = DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
                PropValue::UInt8(4),
            ])),
        };
        let labels: Vec<String> = build_prop_options(&lv_af_desc)
            .into_iter()
            .map(|o| o.label)
            .collect();
        assert_eq!(labels, vec!["AF-S", "AF-F", "MF"]);

        let mut state = AppState::default();
        state.apply_worker_event(WorkerEvent::Connected(Box::new(demo::demo_snapshot())));
        let original = state
            .prop_desc(nikon::LIVE_VIEW_AF_FOCUS)
            .unwrap()
            .clone();
        let attempted = PropOption {
            value: PropValue::UInt8(4),
            label: "MF".to_owned(),
        };
        assert_eq!(
            state.reduce(&Message::SetProp(nikon::LIVE_VIEW_AF_FOCUS, attempted)),
            Some(WorkerCmd::SetProperty {
                code: nikon::LIVE_VIEW_AF_FOCUS,
                value: PropValue::UInt8(4),
            })
        );
        assert_eq!(
            state
                .prop_desc(nikon::LIVE_VIEW_AF_FOCUS)
                .unwrap()
                .current_value,
            PropValue::UInt8(4)
        );
        state.apply_worker_event(WorkerEvent::PropUpdated(original.clone()));
        assert_eq!(
            state
                .prop_desc(nikon::LIVE_VIEW_AF_FOCUS)
                .unwrap()
                .current_value,
            original.current_value
        );
    }
}
