//! Studio GUI state reducer, Iced view composition, keyboard shortcuts, and screenshot hook.

use core::fmt;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use camdriver_frame::{LuminanceHistogram, PreviewOverlayConfig, StreamTrim};
use camdriver_usb::{CameraDescriptor, CameraSelector};
use iced::alignment::{Horizontal, Vertical};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::image::{self, Image};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    button, column, container, pick_list, row, rule, scrollable, slider, space, stack, text,
    text_input,
};
use iced::window::Screenshot;
use iced::{Alignment, ContentFit, Element, Length, Padding, Subscription, Task, window};
use ptp_core::{
    CameraModeContext, DataTypeCode, DevicePropCode, DevicePropDesc, LensDriveDirection,
    LiveViewHeaderInfo, LiveViewSize, PropAccess, PropForm, PropValue, evaluate_control_advisory,
    format_prop_value, is_prop_value_writable, nikon, prop_option_explainer,
};

use crate::demo;
use crate::icons::{StudioIcon, icon_for_prop_value, render_icon};
use crate::png;
use crate::preset::{self, StudioConfig, StudioPreset, UiPreferences};
use crate::selector::{
    OpenPickerId, RichOption, advisory_banner, rich_visual_picker, segmented_visual_bar,
};
use crate::sequence::{CaptureTarget, SequenceKind, SequenceProgress, SequenceSpec};
use crate::stage::{
    PendingStageClick, StageClickOutcome, StageOverlayCanvas, StageOverlayState, StagePointerEvent,
};
use crate::theme::{self, ButtonTone};
use crate::worker::{
    CaptureItem, NoticeKind, ResilienceFlags, StorageSummary, WebcamOutputMode, WebcamStatus,
    WorkerCmd, WorkerEvent, WorkerHandle, capture_dir, format_bytes,
};

const INSPECTOR_WIDTH: f32 = 372.0;
const SCROLLBAR_HIT_WIDTH: f32 = 14.0;
const SCROLLBAR_THUMB_WIDTH: f32 = 8.0;
const CLICK_PULSE_DURATION: Duration = Duration::from_millis(550);
const FINE_KEY_NUDGE_STEP: u16 = 60;
const ZOOM_STEPS: [u8; 4] = [0, 2, 4, 7];
const COLOR_TEMP_PRESETS: [u16; 4] = [3200, 4500, 5600, 6500];
const DEFAULT_GHOST_OPACITY: u8 = 110;
const DEMO_WB_COLOR_TEMP_MIN: f32 = 2500.0;
const DEMO_WB_COLOR_TEMP_MAX: f32 = 10000.0;
const LOW_BATTERY_WARN_THRESHOLD: u8 = 20;

/// Grouped viewfinder overlay toggle flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct OverlayFlags {
    pub show_crop_16x9: bool,
    pub show_thirds: bool,
    pub show_histogram: bool,
    pub show_zebras: bool,
    pub show_peaking: bool,
    pub mirror_horizontal: bool,
}

impl OverlayFlags {
    const fn to_preview_config(self, ghost_opacity: u8) -> PreviewOverlayConfig {
        PreviewOverlayConfig {
            zebras: self.show_zebras,
            focus_peaking: self.show_peaking,
            mirror_horizontal: self.mirror_horizontal,
            ghost_opacity,
        }
    }
}

/// Grouped disclosure state for collapsible inspector panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectionDisclosure {
    pub saves_expanded: bool,
    pub card_files_expanded: bool,
    pub advanced_expanded: bool,
}

/// Action performed on a single viewfinder stage click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageClickMode {
    #[default]
    Focus,
    WbEyedropper,
}

/// Grouped runtime camera session activity flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RuntimeFlags {
    pub reconnecting: bool,
    pub recording: bool,
    pub continuous_af: bool,
}

/// Local snapshot or capture entry available for pinning as an onion-skin ghost overlay.
#[derive(Debug, Clone)]
pub struct LocalSaveEntry {
    pub path: PathBuf,
    pub filename: String,
    pub rgba: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
}

/// Top-level messages driving the GUI reducer.
#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    KeyEvent(keyboard::Event),
    RefreshCameras,
    SelectCamera(CameraOption),
    ToggleConnect,
    ToggleLiveView,
    SelectLvSize(LvSizeOption),
    ToggleWebcam,
    SetWebcamMode(WebcamOutputMode),
    TakeSnapshot,
    CaptureRam,
    CaptureCard,
    ToggleMovie,
    TogglePicker(OpenPickerId),
    SetPropValue(DevicePropCode, PropValue),
    ToggleAutoIso,
    ResetExpComp,
    ColorTempSliderChanged(u16),
    ColorTempSliderReleased,
    Autofocus,
    CancelAutofocus,
    ToggleContinuousAf,
    FocusJogChanged(f32),
    FocusJogReleased,
    SetZoomLevel(u8),
    DriveLens(LensDriveDirection, u16),
    StageEvent(StagePointerEvent),
    ToggleCrop16x9,
    ToggleThirds,
    ToggleHistogram,
    ToggleZebras,
    TogglePeaking,
    ToggleMirror,
    ToggleGhostOverlay,
    PinGhost(usize),
    ClearGhost,
    ToggleWbEyedropper,
    TrimBrightnessChanged(i8),
    TrimContrastChanged(i8),
    TrimWarmthChanged(i8),
    ResetTrim,
    ApplyPreset(usize),
    TogglePresetSave,
    PresetNameChanged(String),
    SaveCurrentPreset,
    ToggleSavesSection,
    ToggleCardFilesSection,
    ToggleAdvancedSection,
    OpenSavesFolder,
    RefreshStorage,
    DownloadCapture(u32, String),
    SequenceShotsChanged(u16),
    SequenceStepChanged(u16),
    SequenceIntervalChanged(u16),
    SequenceTargetChanged(CaptureTarget),
    StartFocusStack,
    StartIntervalometer,
    CancelSequence,
    ToggleAutoStartWebcam,
    ToggleKeepLvAwake,
    ToggleAutoReconnect,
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
    pub persist_enabled: bool,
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
    pub webcam_mode: WebcamOutputMode,
    pub auto_start_webcam: bool,
    pub runtime: RuntimeFlags,
    pub resilience: ResilienceFlags,
    pub af_activity: AfActivity,
    pub focus_jog: f32,
    pub zoom_level: u8,
    pub props: Vec<DevicePropDesc>,
    pub storages: Vec<StorageSummary>,
    pub captures: Vec<CaptureItem>,
    pub local_saves: Vec<LocalSaveEntry>,
    pub ghost_source: Option<String>,
    pub ghost_opacity: u8,
    pub overlays: OverlayFlags,
    pub click_mode: StageClickMode,
    pub trim: StreamTrim,
    pub color_temp_draft: u16,
    pub presets: Vec<StudioPreset>,
    pub active_preset: Option<String>,
    pub preset_draft: Option<String>,
    pub open_picker: Option<OpenPickerId>,
    pub sections: SectionDisclosure,
    pub pending_click: PendingStageClick,
    pub click_pulse: Option<(f32, f32, Instant)>,
    pub sequence_shots: u16,
    pub sequence_focus_step: u16,
    pub sequence_interval_secs: u16,
    pub sequence_target: CaptureTarget,
    pub sequence_progress: Option<SequenceProgress>,
    pub frame_allocation: Option<image::Allocation>,
    pub frame_handle: Option<image::Handle>,
    pub frame_width: u32,
    pub frame_height: u32,
    pub fps: f32,
    pub header_info: Option<LiveViewHeaderInfo>,
    pub histogram: Option<LuminanceHistogram>,
    pub notice: Option<(NoticeKind, String)>,
    pub in_flight: usize,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            demo_mode: false,
            persist_enabled: true,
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
            webcam_mode: WebcamOutputMode::Live,
            auto_start_webcam: false,
            runtime: RuntimeFlags::default(),
            resilience: ResilienceFlags::default(),
            af_activity: AfActivity::Idle,
            focus_jog: 0.0,
            zoom_level: 0,
            props: Vec::new(),
            storages: Vec::new(),
            captures: Vec::new(),
            local_saves: Vec::new(),
            ghost_source: None,
            ghost_opacity: DEFAULT_GHOST_OPACITY,
            overlays: OverlayFlags {
                show_crop_16x9: true,
                ..OverlayFlags::default()
            },
            click_mode: StageClickMode::Focus,
            trim: StreamTrim::default(),
            color_temp_draft: 5000,
            presets: preset::default_presets(),
            active_preset: Some("Webcam Call".to_owned()),
            preset_draft: None,
            open_picker: None,
            sections: SectionDisclosure::default(),
            pending_click: PendingStageClick::new(),
            click_pulse: None,
            sequence_shots: 5,
            sequence_focus_step: 40,
            sequence_interval_secs: 3,
            sequence_target: CaptureTarget::PcRam,
            sequence_progress: None,
            frame_allocation: None,
            frame_handle: None,
            frame_width: 0,
            frame_height: 0,
            fps: 0.0,
            header_info: None,
            histogram: None,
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
        let rgba = demo::demo_frame_rgba();
        let histogram = demo::demo_histogram();
        let mut state = Self {
            demo_mode: true,
            persist_enabled: false,
            overlays: OverlayFlags {
                show_histogram: true,
                show_crop_16x9: false,
                ..OverlayFlags::default()
            },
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
        state.runtime.continuous_af = true;
        state.frame_width = demo::DEMO_WIDTH;
        state.frame_height = demo::DEMO_HEIGHT;
        state.fps = 29.4;
        state.header_info = Some(demo::demo_header());
        state.histogram = Some(histogram);
        state.frame_handle = Some(image::Handle::from_rgba(
            demo::DEMO_WIDTH,
            demo::DEMO_HEIGHT,
            rgba,
        ));
        state.notice = Some(demo::demo_notice());
        state
    }

    /// Applies persisted [`StudioConfig`] values to this state.
    pub fn apply_config(&mut self, cfg: StudioConfig) {
        self.overlays = OverlayFlags {
            show_crop_16x9: cfg.ui.show_crop_16x9,
            show_thirds: cfg.ui.show_thirds,
            show_histogram: cfg.ui.show_histogram,
            show_zebras: cfg.ui.show_zebras,
            show_peaking: cfg.ui.show_peaking,
            mirror_horizontal: cfg.ui.mirror_horizontal,
        };
        self.ghost_opacity = cfg.ui.ghost_opacity;
        self.auto_start_webcam = cfg.ui.auto_start_webcam;
        self.resilience = ResilienceFlags {
            keep_lv_awake: cfg.ui.keep_lv_awake,
            auto_reconnect: cfg.ui.auto_reconnect,
        };
        self.trim = cfg.ui.trim;
        self.active_preset = cfg.ui.active_preset;
        self.presets = cfg.presets;
    }

    /// Snapshots current preferences and presets into a serializable [`StudioConfig`].
    #[must_use]
    pub fn to_config(&self) -> StudioConfig {
        StudioConfig {
            ui: UiPreferences {
                show_crop_16x9: self.overlays.show_crop_16x9,
                show_thirds: self.overlays.show_thirds,
                show_histogram: self.overlays.show_histogram,
                show_zebras: self.overlays.show_zebras,
                show_peaking: self.overlays.show_peaking,
                mirror_horizontal: self.overlays.mirror_horizontal,
                ghost_opacity: self.ghost_opacity,
                auto_start_webcam: self.auto_start_webcam,
                keep_lv_awake: self.resilience.keep_lv_awake,
                auto_reconnect: self.resilience.auto_reconnect,
                trim: self.trim,
                active_preset: self.active_preset.clone(),
                export_dir: None,
            },
            presets: self.presets.clone(),
        }
    }

    fn effective_ghost_opacity(&self) -> u8 {
        if self.ghost_source.is_some() {
            self.ghost_opacity
        } else {
            0
        }
    }

    fn preview_overlay_config(&self) -> PreviewOverlayConfig {
        self.overlays
            .to_preview_config(self.effective_ghost_opacity())
    }

    fn mode_context(&self) -> CameraModeContext {
        CameraModeContext::from_props(&self.props, !self.trim.is_identity())
    }

    /// Applies an event received from the background worker thread.
    pub fn apply_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Cameras(list) => self.apply_cameras_list(&list),
            WorkerEvent::Connected(snap) => self.apply_connected(*snap),
            WorkerEvent::Disconnected => self.apply_disconnected(),
            WorkerEvent::Reconnecting(active) => {
                self.runtime.reconnecting = active;
                if active {
                    self.af_activity = AfActivity::Idle;
                    self.focus_jog = 0.0;
                }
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
            WorkerEvent::WebcamStatus(status) => self.webcam = status,
            WorkerEvent::WebcamOutputModeChanged(mode) => self.webcam_mode = mode,
            WorkerEvent::PropUpdated(desc) => self.apply_prop_updated(desc),
            WorkerEvent::BatteryUpdated(pct) => self.battery_percent = Some(pct),
            WorkerEvent::AutofocusActive(active) => {
                self.af_activity = if active {
                    AfActivity::Focusing
                } else {
                    AfActivity::Idle
                };
            }
            WorkerEvent::ContinuousAfState(enabled) => self.runtime.continuous_af = enabled,
            WorkerEvent::StorageUpdated { storages, captures } => {
                self.storages = storages;
                self.captures = captures;
            }
            WorkerEvent::LocalSaveAdded {
                path,
                filename,
                rgba,
                width,
                height,
            } => {
                self.local_saves.insert(
                    0,
                    LocalSaveEntry {
                        path,
                        filename,
                        rgba,
                        width,
                        height,
                    },
                );
                self.local_saves.truncate(16);
            }
            WorkerEvent::CaptureSaved { label } => self.notice = Some((NoticeKind::Success, label)),
            WorkerEvent::TrimUpdated(trim) => self.trim = trim,
            WorkerEvent::SequenceProgress(progress) => self.sequence_progress = progress,
            WorkerEvent::MovieState(recording) => self.runtime.recording = recording,
            WorkerEvent::Notice { kind, message } => self.notice = Some((kind, message)),
            WorkerEvent::CommandFinished => self.in_flight = self.in_flight.saturating_sub(1),
        }
    }

    fn apply_cameras_list(&mut self, list: &[CameraDescriptor]) {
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

    fn apply_connected(&mut self, snap: crate::worker::ConnectedSnapshot) {
        self.phase = CameraPhase::Connected;
        self.runtime.reconnecting = false;
        self.model = snap.model;
        self.manufacturer = snap.manufacturer;
        self.firmware = snap.firmware;
        self.serial = snap.serial;
        self.battery_percent = snap.battery_percent;
        self.props = snap.props;
        self.storages = snap.storages;
        self.captures = snap.captures;
        if let Some(k) = self
            .prop_desc(nikon::WB_COLOR_TEMP)
            .and_then(|d| d.current_value.as_u64())
            .and_then(|v| u16::try_from(v).ok())
        {
            self.color_temp_draft = k;
        }
        if let Some(z) = self
            .prop_desc(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)
            .and_then(|d| d.current_value.as_u64())
            .and_then(|v| u8::try_from(v).ok())
        {
            self.zoom_level = z;
        }
    }

    fn apply_disconnected(&mut self) {
        self.phase = CameraPhase::Disconnected;
        self.runtime = RuntimeFlags::default();
        self.af_activity = AfActivity::Idle;
        self.focus_jog = 0.0;
        self.webcam = WebcamStatus::off();
        self.webcam_mode = WebcamOutputMode::Live;
        self.battery_percent = None;
        self.props.clear();
        self.storages.clear();
        self.captures.clear();
        self.sequence_progress = None;
        self.frame_allocation = None;
        self.frame_handle = None;
        self.frame_width = 0;
        self.frame_height = 0;
        self.fps = 0.0;
        self.header_info = None;
        self.histogram = None;
    }

    fn apply_prop_updated(&mut self, desc: DevicePropDesc) {
        if desc.code == nikon::WB_COLOR_TEMP
            && let Some(k) = desc.current_value.as_u64().and_then(|v| u16::try_from(v).ok())
        {
            self.color_temp_draft = k;
        }
        if desc.code == nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO
            && let Some(z) = desc.current_value.as_u64().and_then(|v| u8::try_from(v).ok())
        {
            self.zoom_level = z;
        }
        if let Some(existing) = self.props.iter_mut().find(|p| p.code == desc.code) {
            *existing = desc;
        } else {
            self.props.push(desc);
        }
    }

    /// Reduces a GUI [`Message`] into state updates and zero or more [`WorkerCmd`]s.
    /// Returns `(commands, should_persist_config)`.
    pub fn reduce(&mut self, msg: &Message) -> (Vec<WorkerCmd>, bool) {
        let mut cmds = Vec::new();
        let mut persist = false;

        match msg {
            Message::Tick
            | Message::FrameAllocated(_)
            | Message::WindowIdResolved(_)
            | Message::ScreenshotCaptured(_) => {}
            Message::KeyEvent(ev) => self.reduce_key_event(ev, &mut cmds),
            Message::RefreshCameras => {
                if !self.demo_mode {
                    cmds.push(WorkerCmd::RefreshCameras);
                }
            }
            Message::SelectCamera(opt) => self.selected_camera = Some(opt.clone()),
            Message::ToggleConnect
            | Message::ToggleLiveView
            | Message::SelectLvSize(_)
            | Message::ToggleWebcam
            | Message::SetWebcamMode(_) => self.reduce_session(msg, &mut cmds),
            Message::TogglePicker(id) => {
                self.open_picker = if self.open_picker == Some(*id) {
                    None
                } else {
                    Some(*id)
                };
            }
            Message::DismissNotice => self.notice = None,
            Message::StageEvent(ev) => self.reduce_stage_event(*ev, &mut cmds),
            Message::ToggleCrop16x9
            | Message::ToggleThirds
            | Message::ToggleHistogram
            | Message::ToggleZebras
            | Message::TogglePeaking
            | Message::ToggleMirror
            | Message::ToggleGhostOverlay
            | Message::PinGhost(_)
            | Message::ClearGhost
            | Message::ToggleWbEyedropper
            | Message::TrimBrightnessChanged(_)
            | Message::TrimContrastChanged(_)
            | Message::TrimWarmthChanged(_)
            | Message::ResetTrim => persist = self.reduce_overlay_or_trim(msg, &mut cmds),
            Message::ApplyPreset(_)
            | Message::TogglePresetSave
            | Message::PresetNameChanged(_)
            | Message::SaveCurrentPreset
            | Message::ToggleAutoStartWebcam
            | Message::ToggleKeepLvAwake
            | Message::ToggleAutoReconnect => {
                persist = self.reduce_preset_or_resilience(msg, &mut cmds);
            }
            Message::ToggleSavesSection => {
                self.sections.saves_expanded = !self.sections.saves_expanded;
            }
            Message::ToggleCardFilesSection => {
                self.sections.card_files_expanded = !self.sections.card_files_expanded;
            }
            Message::ToggleAdvancedSection => {
                self.sections.advanced_expanded = !self.sections.advanced_expanded;
            }
            Message::OpenSavesFolder => {
                let target_dir = self
                    .local_saves
                    .first()
                    .and_then(|s| s.path.parent().map(PathBuf::from))
                    .unwrap_or_else(capture_dir);
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Info,
                        format!("Demo folder: {}", target_dir.display()),
                    ));
                } else {
                    open_folder_async(target_dir);
                }
            }
            other => self.reduce_control(other, &mut cmds),
        }

        (cmds, persist)
    }

    fn reduce_key_event(&mut self, ev: &keyboard::Event, cmds: &mut Vec<WorkerCmd>) {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = ev else {
            return;
        };
        if modifiers.control() || modifiers.alt() || modifiers.logo() {
            return;
        }
        if matches!(key, Key::Named(Named::Escape)) {
            self.handle_escape(cmds);
            return;
        }
        if self.preset_draft.is_some() {
            return;
        }
        match key {
            Key::Character(ch) => match ch.to_ascii_lowercase().as_str() {
                "f" => self.reduce_control(&Message::Autofocus, cmds),
                "s" => self.reduce_control(&Message::TakeSnapshot, cmds),
                "z" => {
                    let next = next_zoom_step(self.zoom_level, true);
                    self.reduce_control(&Message::SetZoomLevel(next), cmds);
                }
                "g" => {
                    let _ = self.reduce_overlay_or_trim(&Message::ToggleThirds, cmds);
                }
                "p" => {
                    let _ = self.reduce_overlay_or_trim(&Message::TogglePeaking, cmds);
                }
                "m" => {
                    if self.webcam.enabled {
                        let next_mode = match self.webcam_mode {
                            WebcamOutputMode::Live => WebcamOutputMode::Frozen,
                            WebcamOutputMode::Frozen => WebcamOutputMode::Privacy,
                            WebcamOutputMode::Privacy => WebcamOutputMode::Live,
                        };
                        self.reduce_session(&Message::SetWebcamMode(next_mode), cmds);
                    } else {
                        let _ = self.reduce_overlay_or_trim(&Message::ToggleMirror, cmds);
                    }
                }
                "[" => self.reduce_control(
                    &Message::DriveLens(LensDriveDirection::Closer, FINE_KEY_NUDGE_STEP),
                    cmds,
                ),
                "]" => self.reduce_control(
                    &Message::DriveLens(LensDriveDirection::Farther, FINE_KEY_NUDGE_STEP),
                    cmds,
                ),
                _ => {}
            },
            Key::Named(Named::ArrowLeft) => self.reduce_control(
                &Message::DriveLens(LensDriveDirection::Closer, FINE_KEY_NUDGE_STEP),
                cmds,
            ),
            Key::Named(Named::ArrowRight) => self.reduce_control(
                &Message::DriveLens(LensDriveDirection::Farther, FINE_KEY_NUDGE_STEP),
                cmds,
            ),
            _ => {}
        }
    }

    fn handle_escape(&mut self, cmds: &mut Vec<WorkerCmd>) {
        if self.open_picker.take().is_some() {
            return;
        }
        if self.preset_draft.take().is_some() {
            return;
        }
        if self.click_mode == StageClickMode::WbEyedropper {
            self.click_mode = StageClickMode::Focus;
            return;
        }
        if self.sequence_progress.is_some() {
            self.sequence_progress = None;
            if !self.demo_mode {
                cmds.push(WorkerCmd::CancelSequence);
            }
            return;
        }
        if self.af_activity == AfActivity::Focusing && !self.demo_mode {
            cmds.push(WorkerCmd::CancelAutofocus);
        }
    }

    fn reduce_session(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) {
        match msg {
            Message::ToggleConnect => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Info,
                        "Demo mode simulates a connected Nikon D850".to_owned(),
                    ));
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::Disconnect);
                } else {
                    let selector = self
                        .selected_camera
                        .as_ref()
                        .map_or(CameraSelector::First, |c| c.selector.clone());
                    cmds.push(WorkerCmd::Connect(selector));
                }
            }
            Message::ToggleLiveView => {
                if self.demo_mode {
                    self.phase = if self.is_live_view_active() {
                        CameraPhase::Connected
                    } else {
                        CameraPhase::LiveView
                    };
                } else if self.is_live_view_active() {
                    cmds.push(WorkerCmd::StopLiveView);
                } else {
                    cmds.push(WorkerCmd::StartLiveView(self.lv_size.0));
                }
            }
            Message::SelectLvSize(opt) => {
                self.lv_size = *opt;
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::SetLiveViewSize(opt.0));
                }
            }
            Message::ToggleWebcam => {
                if self.demo_mode {
                    self.webcam.enabled = !self.webcam.enabled;
                    self.webcam.streaming = self.webcam.enabled;
                    if !self.webcam.enabled {
                        self.webcam_mode = WebcamOutputMode::Live;
                    }
                } else {
                    cmds.push(WorkerCmd::SetWebcamEnabled(!self.webcam.enabled));
                }
            }
            Message::SetWebcamMode(mode) => {
                let target = if self.webcam_mode == *mode && *mode != WebcamOutputMode::Live {
                    WebcamOutputMode::Live
                } else {
                    *mode
                };
                self.webcam_mode = target;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetWebcamOutputMode(target));
                }
            }
            _ => {}
        }
    }

    fn reduce_stage_event(&mut self, ev: StagePointerEvent, cmds: &mut Vec<WorkerCmd>) {
        match ev {
            StagePointerEvent::Click { u, v, at } => {
                if self.click_mode == StageClickMode::WbEyedropper {
                    self.click_mode = StageClickMode::Focus;
                    self.pending_click.cancel();
                    if self.demo_mode {
                        self.notice = Some((
                            NoticeKind::Info,
                            "Demo WB eyedropper sampled neutral patch".to_owned(),
                        ));
                    } else if self.is_live_view_active() {
                        cmds.push(WorkerCmd::SampleWbEyedropper {
                            u,
                            v,
                            mirrored: self.overlays.mirror_horizontal,
                        });
                    }
                    return;
                }
                if let StageClickOutcome::ZoomToggle { .. } =
                    self.pending_click.on_click(u, v, at)
                {
                    let target = if self.zoom_level > 0 { 0 } else { 4 };
                    self.reduce_control(&Message::SetZoomLevel(target), cmds);
                }
            }
            StagePointerEvent::ScrollZoom { delta_y } => {
                self.pending_click.cancel();
                let target = next_zoom_step(self.zoom_level, delta_y > 0.0);
                self.reduce_control(&Message::SetZoomLevel(target), cmds);
            }
            StagePointerEvent::DragDelta { .. } => {
                self.pending_click.cancel();
            }
        }
    }

    fn reduce_overlay_or_trim(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) -> bool {
        let mut persist = false;
        let mut sync_overlays = false;
        let mut sync_trim = false;

        match msg {
            Message::ToggleCrop16x9 => {
                self.overlays.show_crop_16x9 = !self.overlays.show_crop_16x9;
                persist = true;
            }
            Message::ToggleThirds => {
                self.overlays.show_thirds = !self.overlays.show_thirds;
                persist = true;
            }
            Message::ToggleHistogram => {
                self.overlays.show_histogram = !self.overlays.show_histogram;
                persist = true;
            }
            Message::ToggleZebras => {
                self.overlays.show_zebras = !self.overlays.show_zebras;
                sync_overlays = true;
                persist = true;
            }
            Message::TogglePeaking => {
                self.overlays.show_peaking = !self.overlays.show_peaking;
                sync_overlays = true;
                persist = true;
            }
            Message::ToggleMirror => {
                self.overlays.mirror_horizontal = !self.overlays.mirror_horizontal;
                sync_overlays = true;
                persist = true;
            }
            Message::ToggleGhostOverlay => {
                if self.ghost_source.is_some() {
                    self.ghost_opacity = if self.ghost_opacity > 0 {
                        0
                    } else {
                        DEFAULT_GHOST_OPACITY
                    };
                    sync_overlays = true;
                    persist = true;
                } else if !self.local_saves.is_empty() {
                    self.pin_ghost_index(0, cmds);
                } else {
                    self.sections.saves_expanded = true;
                    self.notice = Some((
                        NoticeKind::Info,
                        "Take a Snapshot first, then pin it as an onion-skin Ghost".to_owned(),
                    ));
                }
            }
            Message::PinGhost(idx) => {
                self.pin_ghost_index(*idx, cmds);
            }
            Message::ClearGhost => {
                self.ghost_source = None;
                sync_overlays = true;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetGhostFrame(None));
                }
            }
            Message::ToggleWbEyedropper => {
                self.click_mode = if self.click_mode == StageClickMode::WbEyedropper {
                    StageClickMode::Focus
                } else {
                    StageClickMode::WbEyedropper
                };
            }
            Message::TrimBrightnessChanged(v) => {
                self.trim = StreamTrim::new(*v, self.trim.contrast, self.trim.warmth);
                sync_trim = true;
                persist = true;
            }
            Message::TrimContrastChanged(v) => {
                self.trim = StreamTrim::new(self.trim.brightness, *v, self.trim.warmth);
                sync_trim = true;
                persist = true;
            }
            Message::TrimWarmthChanged(v) => {
                self.trim = StreamTrim::new(self.trim.brightness, self.trim.contrast, *v);
                sync_trim = true;
                persist = true;
            }
            Message::ResetTrim => {
                self.trim = StreamTrim::default();
                sync_trim = true;
                persist = true;
            }
            _ => {}
        }

        if sync_overlays && !self.demo_mode {
            cmds.push(WorkerCmd::SetPreviewOverlays(self.preview_overlay_config()));
        }
        if sync_trim && !self.demo_mode {
            cmds.push(WorkerCmd::SetStreamTrim(self.trim));
        }
        persist
    }

    fn pin_ghost_index(&mut self, idx: usize, cmds: &mut Vec<WorkerCmd>) {
        if let Some(entry) = self.local_saves.get(idx).cloned() {
            self.ghost_source = Some(entry.filename);
            if self.ghost_opacity == 0 {
                self.ghost_opacity = DEFAULT_GHOST_OPACITY;
            }
            if !self.demo_mode {
                cmds.push(WorkerCmd::SetGhostFrame(Some(entry.rgba)));
                cmds.push(WorkerCmd::SetPreviewOverlays(self.preview_overlay_config()));
            }
        }
    }

    fn reduce_preset_or_resilience(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) -> bool {
        match msg {
            Message::ApplyPreset(idx) => {
                let Some(preset) = self.presets.get(*idx).cloned() else {
                    return false;
                };
                self.active_preset = Some(preset.name.clone());
                self.trim = preset.trim;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetStreamTrim(preset.trim));
                }
                for (code_u16, raw_val) in preset.props {
                    let code = DevicePropCode(code_u16);
                    if let Some(desc) = self.prop_desc(code).cloned()
                        && let Ok(val) = PropValue::from_i64_for_type(desc.data_type, raw_val)
                    {
                        self.reduce_control(&Message::SetPropValue(code, val), cmds);
                    }
                }
                self.notice = Some((
                    NoticeKind::Info,
                    format!("Applied preset \"{}\"", preset.name),
                ));
                true
            }
            Message::TogglePresetSave => {
                self.preset_draft = if self.preset_draft.is_some() {
                    None
                } else {
                    Some(String::new())
                };
                false
            }
            Message::PresetNameChanged(name) => {
                if let Some(buf) = self.preset_draft.as_mut() {
                    buf.clone_from(name);
                }
                false
            }
            Message::SaveCurrentPreset => {
                let trimmed = self
                    .preset_draft
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if trimmed.is_empty() {
                    return false;
                }
                let props = self.collect_preset_props();
                let new_preset = StudioPreset {
                    name: trimmed.clone(),
                    description: "Custom saved studio preset.".to_owned(),
                    props,
                    trim: self.trim,
                };
                if let Some(existing) = self.presets.iter_mut().find(|p| p.name == new_preset.name)
                {
                    *existing = new_preset;
                } else {
                    self.presets.push(new_preset);
                }
                self.active_preset = Some(trimmed.clone());
                self.preset_draft = None;
                self.notice = Some((NoticeKind::Success, format!("Saved preset \"{trimmed}\"")));
                true
            }
            Message::ToggleAutoStartWebcam => {
                self.auto_start_webcam = !self.auto_start_webcam;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetAutoStartWebcam(self.auto_start_webcam));
                }
                true
            }
            Message::ToggleKeepLvAwake => {
                self.resilience.keep_lv_awake = !self.resilience.keep_lv_awake;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetResilience(self.resilience));
                }
                true
            }
            Message::ToggleAutoReconnect => {
                self.resilience.auto_reconnect = !self.resilience.auto_reconnect;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::SetResilience(self.resilience));
                }
                true
            }
            _ => false,
        }
    }

    fn collect_preset_props(&self) -> Vec<(u16, i64)> {
        const KEYS: [DevicePropCode; 8] = [
            DevicePropCode::EXPOSURE_PROGRAM_MODE,
            DevicePropCode::EXPOSURE_METERING_MODE,
            DevicePropCode::EXPOSURE_INDEX,
            nikon::ISO_AUTO,
            DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
            DevicePropCode::WHITE_BALANCE,
            nikon::WB_COLOR_TEMP,
            nikon::ACTIVE_PIC_CTRL_ITEM,
        ];
        let mut out = Vec::new();
        for code in KEYS {
            if let Some(desc) = self.prop_desc(code)
                && let Some(v) = desc.current_value.as_i64()
            {
                out.push((code.0, v));
            }
        }
        out
    }

    fn reduce_control(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) {
        match msg {
            Message::TakeSnapshot
            | Message::CaptureRam
            | Message::CaptureCard
            | Message::ToggleMovie => self.reduce_capture(msg, cmds),
            Message::SetPropValue(code, val) => {
                self.open_picker = None;
                if *code == nikon::WB_COLOR_TEMP
                    && let Some(k) = val.as_u64().and_then(|v| u16::try_from(v).ok())
                {
                    self.color_temp_draft = k;
                }
                if let Some(desc) = self.props.iter_mut().find(|p| p.code == *code) {
                    desc.current_value = val.clone();
                }
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::SetProperty {
                        code: *code,
                        value: val.clone(),
                    });
                }
            }
            Message::ToggleAutoIso => {
                let current = self
                    .prop_desc(nikon::ISO_AUTO)
                    .and_then(|d| d.current_value.as_u64())
                    .unwrap_or(0);
                let next = u8::from(current == 0);
                self.reduce_control(
                    &Message::SetPropValue(nikon::ISO_AUTO, PropValue::UInt8(next)),
                    cmds,
                );
            }
            Message::ResetExpComp => {
                if let Some(desc) = self.prop_desc(DevicePropCode::EXPOSURE_BIAS_COMPENSATION)
                    && let Ok(zero) = PropValue::from_i64_for_type(desc.data_type, 0)
                {
                    self.reduce_control(
                        &Message::SetPropValue(DevicePropCode::EXPOSURE_BIAS_COMPENSATION, zero),
                        cmds,
                    );
                }
            }
            Message::ColorTempSliderChanged(kelvin) => self.color_temp_draft = *kelvin,
            Message::ColorTempSliderReleased => self.reduce_control(
                &Message::SetPropValue(
                    nikon::WB_COLOR_TEMP,
                    PropValue::UInt16(self.color_temp_draft),
                ),
                cmds,
            ),
            Message::RefreshStorage => {
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::RefreshStorage);
                }
            }
            Message::DownloadCapture(handle, filename) => {
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        format!("Simulated download: {filename}"),
                    ));
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::DownloadObject {
                        handle: *handle,
                        filename: filename.clone(),
                    });
                }
            }
            other => self.reduce_focus_and_zoom(other, cmds),
        }
    }

    fn reduce_capture(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) {
        match msg {
            Message::TakeSnapshot => {
                if self.demo_mode {
                    let filename = format!("snapshot_demo_{}.png", self.local_saves.len() + 1);
                    let rgba: Arc<[u8]> = Arc::from(vec![80u8; 64 * 4]);
                    self.local_saves.insert(
                        0,
                        LocalSaveEntry {
                            path: capture_dir().join(&filename),
                            filename: filename.clone(),
                            rgba,
                            width: 8,
                            height: 8,
                        },
                    );
                    self.notice = Some((
                        NoticeKind::Success,
                        format!("Simulated snapshot saved: {filename}"),
                    ));
                } else if self.is_live_view_active() {
                    cmds.push(WorkerCmd::TakeSnapshot);
                }
            }
            Message::CaptureRam => {
                self.open_picker = None;
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        "Simulated capture saved to ~/Pictures/camdriver/DSC_4822.JPG".to_owned(),
                    ));
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::CaptureRam);
                }
            }
            Message::CaptureCard => {
                self.open_picker = None;
                if self.demo_mode {
                    self.notice = Some((
                        NoticeKind::Success,
                        "Simulated capture stored on XQD Slot 1".to_owned(),
                    ));
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::CaptureCard);
                }
            }
            Message::ToggleMovie => {
                if self.demo_mode {
                    self.runtime.recording = !self.runtime.recording;
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::SetMovieRecording(!self.runtime.recording));
                }
            }
            _ => {}
        }
    }

    fn reduce_focus_and_zoom(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) {
        match msg {
            Message::Autofocus => {
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::Autofocus);
                }
            }
            Message::CancelAutofocus => {
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::CancelAutofocus);
                }
            }
            Message::ToggleContinuousAf => {
                if self.demo_mode {
                    self.runtime.continuous_af = !self.runtime.continuous_af;
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::SetContinuousAf(!self.runtime.continuous_af));
                }
            }
            Message::FocusJogChanged(v) => {
                let clamped = if v.is_finite() {
                    v.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                self.focus_jog = clamped;
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::SetFocusJog(clamped));
                }
            }
            Message::FocusJogReleased => {
                self.focus_jog = 0.0;
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::SetFocusJog(0.0));
                }
            }
            Message::SetZoomLevel(level) => {
                self.zoom_level = (*level).min(7);
                if let Some(desc) = self
                    .props
                    .iter_mut()
                    .find(|p| p.code == nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)
                {
                    desc.current_value = PropValue::UInt8(self.zoom_level);
                }
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::SetLiveViewZoom(self.zoom_level));
                }
            }
            Message::DriveLens(direction, step) => {
                if !self.demo_mode && self.is_connected() {
                    cmds.push(WorkerCmd::DriveLens {
                        direction: *direction,
                        step: *step,
                    });
                }
            }
            other => self.reduce_sequence(other, cmds),
        }
    }

    fn reduce_sequence(&mut self, msg: &Message, cmds: &mut Vec<WorkerCmd>) {
        match msg {
            Message::SequenceShotsChanged(v) => self.sequence_shots = (*v).clamp(1, 200),
            Message::SequenceStepChanged(v) => self.sequence_focus_step = (*v).clamp(5, 800),
            Message::SequenceIntervalChanged(v) => {
                self.sequence_interval_secs = (*v).clamp(1, 600);
            }
            Message::SequenceTargetChanged(t) => self.sequence_target = *t,
            Message::StartFocusStack => {
                let spec = SequenceSpec {
                    kind: SequenceKind::FocusStack {
                        shots: self.sequence_shots,
                        step: self.sequence_focus_step,
                        direction: LensDriveDirection::Farther,
                    },
                    target: self.sequence_target,
                };
                if self.demo_mode {
                    self.sequence_progress = Some(SequenceProgress {
                        completed: 0,
                        total: self.sequence_shots,
                        active: true,
                        label: format!("Focus Stack 0/{}", self.sequence_shots),
                    });
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::StartSequence(spec));
                }
            }
            Message::StartIntervalometer => {
                let spec = SequenceSpec {
                    kind: SequenceKind::Intervalometer {
                        shots: self.sequence_shots,
                        interval: Duration::from_secs(u64::from(self.sequence_interval_secs)),
                    },
                    target: self.sequence_target,
                };
                if self.demo_mode {
                    self.sequence_progress = Some(SequenceProgress {
                        completed: 0,
                        total: self.sequence_shots,
                        active: true,
                        label: format!("Interval 0/{}", self.sequence_shots),
                    });
                } else if self.is_connected() {
                    cmds.push(WorkerCmd::StartSequence(spec));
                }
            }
            Message::CancelSequence => {
                self.sequence_progress = None;
                if !self.demo_mode {
                    cmds.push(WorkerCmd::CancelSequence);
                }
            }
            _ => {}
        }
    }

    fn prop_desc(&self, code: DevicePropCode) -> Option<&DevicePropDesc> {
        self.props.iter().find(|p| p.code == code)
    }

    fn health_status(&self) -> (String, bool) {
        if self.runtime.reconnecting {
            return ("Reconnecting…".to_owned(), true);
        }
        if !self.is_connected() {
            return ("No Camera".to_owned(), false);
        }
        let mut parts = Vec::with_capacity(4);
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
        let mut warn = false;
        if let Some(pct) = self.battery_percent {
            parts.push(format!("{pct}%"));
            if pct <= LOW_BATTERY_WARN_THRESHOLD {
                warn = true;
            }
        }
        if let Some(lv_bits) = self
            .prop_desc(nikon::LIVE_VIEW_PROHIBIT_CONDITION)
            .and_then(|d| d.current_value.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            && lv_bits != 0
        {
            warn = true;
            let reasons = nikon::decode_live_view_prohibit(lv_bits);
            if let Some(first) = reasons.first() {
                parts.push(format!("LV: {first}"));
            }
        }
        if let Some(mov_bits) = self
            .prop_desc(nikon::START_MOVIE_REC_PROHIBIT_CONDITION)
            .and_then(|d| d.current_value.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            && mov_bits != 0
        {
            warn = true;
            let reasons = nikon::decode_movie_prohibit(mov_bits);
            if let Some(first) = reasons.first() {
                parts.push(format!("Mov: {first}"));
            }
        }
        (parts.join(" · "), warn)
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
    /// Creates the application, skipping `studio.toml` when `--demo` or `--screenshot` is active.
    pub fn boot(
        demo_mode: bool,
        screenshot_path: Option<PathBuf>,
        auto_webcam_flag: bool,
    ) -> (Self, Task<Message>) {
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

        let persist_enabled = screenshot_path.is_none();
        let mut state = AppState {
            persist_enabled,
            ..AppState::default()
        };
        if persist_enabled {
            state.apply_config(preset::load_config());
        }
        let initial_webcam = auto_webcam_flag || state.auto_start_webcam;
        let worker = match WorkerHandle::spawn(
            initial_webcam,
            state.trim,
            state.preview_overlay_config(),
            state.resilience,
        ) {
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
        if let Some(hist) = frame.histogram {
            self.state.histogram = Some(hist);
        }
        self.frame_upload_in_flight = true;

        let handle = image::Handle::from_rgba(frame.width, frame.height, frame.rgba);
        image::allocate(handle).map(|res| Message::FrameAllocated(res.ok()))
    }

    fn dispatch_cmds(&mut self, cmds: Vec<WorkerCmd>) {
        if let Some(worker) = self.worker.as_ref() {
            for cmd in cmds {
                if worker.send(cmd) {
                    self.state.in_flight = self.state.in_flight.saturating_add(1);
                }
            }
        }
    }

    /// Handles application messages and drains worker events.
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                let now = Instant::now();
                if let Some((_, _, at)) = self.state.click_pulse
                    && now.saturating_duration_since(at) >= CLICK_PULSE_DURATION
                {
                    self.state.click_pulse = None;
                }
                if let Some(StageClickOutcome::Focus { u, v }) =
                    self.state.pending_click.poll_due(now)
                {
                    self.state.click_pulse = Some((u, v, now));
                    if !self.state.demo_mode && self.state.is_live_view_active() {
                        self.dispatch_cmds(vec![WorkerCmd::ClickToFocus {
                            u,
                            v,
                            mirrored: self.state.overlays.mirror_horizontal,
                            trigger_af: true,
                        }]);
                    }
                }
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
                let (cmds, persist) = self.state.reduce(&other);
                self.dispatch_cmds(cmds);
                if persist && self.state.persist_enabled {
                    let _ = preset::save_config(&self.state.to_config());
                }
                Task::none()
            }
        }
    }

    /// Subscribes to keyboard shortcuts and frame ticks while active.
    pub fn subscription(&self) -> Subscription<Message> {
        let keys = keyboard::listen().map(Message::KeyEvent);
        let needs_ticks = self.state.is_live_view_active()
            || self.state.in_flight > 0
            || self.state.webcam.enabled
            || self.state.runtime.reconnecting
            || self.state.pending_click.is_pending()
            || self.state.click_pulse.is_some()
            || self.state.sequence_progress.is_some()
            || self.screenshot_path.is_some();
        if needs_ticks {
            Subscription::batch([keys, window::frames().map(|_| Message::Tick)])
        } else {
            keys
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

        let mut root = column![
            top_bar,
            rule::horizontal(1).style(theme::hairline_rule),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        if self.state.open_picker == Some(OpenPickerId::ShootMenu) {
            root = root.push(view_shoot_menu_popover(&self.state));
        }

        root.push(body).into()
    }
}

fn next_zoom_step(current: u8, zoom_in: bool) -> u8 {
    let idx = ZOOM_STEPS
        .iter()
        .position(|&z| z >= current)
        .unwrap_or(ZOOM_STEPS.len() - 1);
    if zoom_in {
        ZOOM_STEPS
            .get((idx + 1) % ZOOM_STEPS.len())
            .copied()
            .unwrap_or(0)
    } else if idx == 0 {
        0
    } else {
        ZOOM_STEPS.get(idx - 1).copied().unwrap_or(0)
    }
}

fn open_folder_async(path: PathBuf) {
    let _ = Command::new("xdg-open").arg(path).spawn();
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
        .padding([6, 9])
        .style(theme::button_style(tone));
    if let Some(msg) = on_press {
        btn = btn.on_press(msg);
    }
    theme::arrow_cursor(btn)
}

fn icon_button<'a>(
    icon: StudioIcon,
    label: &'static str,
    tone: ButtonTone,
    on_press: Option<Message>,
    icon_size: f32,
) -> Element<'a, Message> {
    let fg = if on_press.is_none() {
        theme::TEXT_MUTED
    } else {
        match tone {
            ButtonTone::LiveActive => theme::ACCENT_LIVE_TEXT,
            ButtonTone::WebcamActive => theme::ACCENT_WEBCAM_TEXT,
            ButtonTone::RecordActive => theme::ACCENT_REC_TEXT,
            _ => theme::TEXT_PRIMARY,
        }
    };
    let content = row![
        render_icon(icon, icon_size, fg),
        text(label).size(theme::FONT_SM).color(fg),
    ]
    .spacing(theme::SPACE_1)
    .align_y(Vertical::Center);

    let mut btn = button(content)
        .padding([6, 9])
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

    let (health_text, is_warn) = state.health_status();
    let (chip_bg, chip_border, chip_text) = if is_warn {
        (
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        )
    } else if connected {
        (theme::BG_ELEVATED, theme::BORDER_SUBTLE, theme::TEXT_PRIMARY)
    } else {
        (theme::BG_SURFACE, theme::BORDER_SUBTLE, theme::TEXT_MUTED)
    };
    let mut chip_content = row![].spacing(theme::SPACE_1).align_y(Vertical::Center);
    if is_warn {
        chip_content = chip_content.push(render_icon(StudioIcon::Warning, 13.0, chip_text));
    }
    chip_content = chip_content.push(text(health_text).size(theme::FONT_SM).color(chip_text));
    let model_chip = container(chip_content)
        .padding([5, 9])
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
        .padding(Padding::from([10.0, 16.0]))
        .style(theme::surface_bar)
        .into()
}

fn view_top_bar_actions(state: &AppState, connected: bool) -> Element<'_, Message> {
    let lv_active = state.is_live_view_active();
    let lv_size_picker = theme::arrow_cursor(
        pick_list(
            LvSizeOption::ALL.as_slice(),
            Some(state.lv_size),
            Message::SelectLvSize,
        )
        .text_size(theme::FONT_SM)
        .padding([6, 8])
        .width(Length::Fixed(116.0))
        .style(theme::pick_list_style)
        .menu_style(theme::menu_style),
    );

    let mut actions = row![
        studio_button(
            if lv_active { "Live View On" } else { "Live View" },
            if lv_active {
                ButtonTone::LiveActive
            } else {
                ButtonTone::Neutral
            },
            connected.then_some(Message::ToggleLiveView),
        ),
        lv_size_picker,
        studio_button(
            if state.webcam.streaming {
                "Webcam Live"
            } else if state.webcam.enabled {
                "Webcam Idle"
            } else {
                "PW Webcam"
            },
            if state.webcam.enabled {
                ButtonTone::WebcamActive
            } else {
                ButtonTone::Neutral
            },
            connected.then_some(Message::ToggleWebcam),
        ),
    ]
    .spacing(theme::SPACE_1)
    .align_y(Alignment::Center);

        if state.webcam.enabled {
            actions = actions.push(view_webcam_mode_pills(state.webcam_mode));
        }

        actions
            .push(icon_button(
                StudioIcon::Snapshot,
                "Snapshot",
                ButtonTone::Primary,
                lv_active.then_some(Message::TakeSnapshot),
                14.0,
            ))
            .push(view_shoot_button(
                connected,
                state.open_picker == Some(OpenPickerId::ShootMenu),
            ))
            .push(studio_button(
                if state.runtime.recording {
                    "Stop Rec"
                } else {
                    "Record"
                },
                if state.runtime.recording {
                    ButtonTone::RecordActive
                } else {
                    ButtonTone::Neutral
                },
                connected.then_some(Message::ToggleMovie),
            ))
            .into()
}

fn view_webcam_mode_pills<'a>(mode: WebcamOutputMode) -> Element<'a, Message> {
    row![
        icon_button(
            StudioIcon::Freeze,
            "Freeze",
            if mode == WebcamOutputMode::Frozen {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            },
            Some(Message::SetWebcamMode(WebcamOutputMode::Frozen)),
            13.0,
        ),
        icon_button(
            StudioIcon::Privacy,
            "Privacy",
            if mode == WebcamOutputMode::Privacy {
                ButtonTone::RecordActive
            } else {
                ButtonTone::Neutral
            },
            Some(Message::SetWebcamMode(WebcamOutputMode::Privacy)),
            13.0,
        ),
    ]
    .spacing(theme::SPACE_1)
    .align_y(Alignment::Center)
    .into()
}

fn view_shoot_button<'a>(connected: bool, shoot_open: bool) -> Element<'a, Message> {
    theme::arrow_cursor(
        button(
            row![
                render_icon(StudioIcon::Shutter45Mp, 14.0, theme::TEXT_PRIMARY),
                text("Shoot 45MP")
                    .size(theme::FONT_SM)
                    .color(theme::TEXT_PRIMARY),
                render_icon(
                    StudioIcon::ChevronDown,
                    12.0,
                    if shoot_open {
                        theme::ACCENT_PRIMARY_BORDER
                    } else {
                        theme::TEXT_SECONDARY
                    },
                ),
            ]
            .spacing(theme::SPACE_1)
            .align_y(Vertical::Center),
        )
        .padding([6, 9])
        .style(theme::button_style(if shoot_open {
            ButtonTone::Primary
        } else {
            ButtonTone::Neutral
        }))
        .on_press_maybe(connected.then_some(Message::TogglePicker(OpenPickerId::ShootMenu))),
    )
}

fn view_shoot_menu_popover(state: &AppState) -> Element<'_, Message> {
    let connected = state.is_connected();
    let item = |title: &'static str, desc: &'static str, msg: Message| {
        theme::arrow_cursor(
            button(
                row![
                    render_icon(StudioIcon::Shutter45Mp, 16.0, theme::TEXT_PRIMARY),
                    column![
                        text(title).size(theme::FONT_SM).color(theme::TEXT_PRIMARY),
                        text(desc).size(theme::FONT_XS).color(theme::TEXT_MUTED),
                    ]
                    .spacing(2.0),
                ]
                .spacing(theme::SPACE_2)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .padding(Padding::from([8.0, 10.0]))
            .style(theme::button_style(ButtonTone::Subtle))
            .on_press_maybe(connected.then_some(msg)),
        )
    };

    let card = container(
        column![
            item(
                "Photo → PC (RAM)",
                "Triggers mechanical shutter and saves full-res JPEG/RAW to ~/Pictures/camdriver.",
                Message::CaptureRam,
            ),
            item(
                "Photo → Card",
                "Triggers mechanical shutter and writes full-res image to camera XQD/SD slot.",
                Message::CaptureCard,
            ),
        ]
        .spacing(2.0),
    )
    .width(Length::Fixed(340.0))
    .padding(Padding::from([4.0, 4.0]))
    .style(theme::chip_style(theme::BG_SURFACE, theme::BORDER_STRONG));

    container(row![space::horizontal(), card])
        .width(Length::Fill)
        .padding(Padding::from([4.0, 16.0]))
        .style(theme::canvas_stage)
        .into()
}

fn view_stage(state: &AppState) -> Element<'_, Message> {
    let active_handle = state
        .frame_allocation
        .as_ref()
        .map(image::Allocation::handle)
        .or(state.frame_handle.as_ref());

    let click_pulse = state.click_pulse.map(|(u, v, at)| {
        let elapsed = at.elapsed().as_secs_f32();
        let total = CLICK_PULSE_DURATION.as_secs_f32();
        (u, v, (1.0 - elapsed / total).clamp(0.0, 1.0))
    });

    let viewport_content: Element<'_, Message> = if let Some(handle) = active_handle {
        let img = container(
            Image::new(handle.clone())
                .content_fit(ContentFit::Contain)
                .expand(true),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);

        let overlay = StageOverlayCanvas::new(
            StageOverlayState {
                video_w: state.frame_width,
                video_h: state.frame_height,
                show_crop_16x9: state.overlays.show_crop_16x9,
                show_thirds: state.overlays.show_thirds,
                show_histogram: state.overlays.show_histogram,
                histogram: state.histogram.as_ref(),
                header: state.header_info,
                mirrored: state.overlays.mirror_horizontal,
                click_pulse,
                wb_eyedropper_armed: state.click_mode == StageClickMode::WbEyedropper,
                zoom_active: state.zoom_level > 0,
            },
            Message::StageEvent,
        )
        .view();

        container(
            stack![img, overlay]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(1)
        .style(theme::viewfinder_frame)
        .into()
    } else {
        view_stage_placeholder(state)
    };

    let mut stage_col = column![
        container(viewport_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: theme::SPACE_4,
                right: theme::SPACE_4,
                bottom: theme::SPACE_2,
                left: theme::SPACE_4,
            })
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .style(theme::canvas_stage),
        view_stage_hud_bar(state),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    if let Some((kind, message)) = state.notice.as_ref() {
        stage_col = stage_col.push(view_notice_banner(*kind, message));
    }

    stage_col
        .push(rule::horizontal(1).style(theme::hairline_rule))
        .push(view_telemetry_bar(state))
        .into()
}

fn view_stage_placeholder(state: &AppState) -> Element<'_, Message> {
    let title = if state.runtime.reconnecting {
        "Reconnecting to camera…"
    } else if state.is_connected() {
        "Live View is paused"
    } else {
        "No camera connected"
    };
    let hint = if state.runtime.reconnecting {
        "PipeWire webcam stays active showing a standby slate until USB returns."
    } else if state.is_connected() {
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
}

fn hud_pill<'a>(
    icon: StudioIcon,
    label: &'static str,
    active: bool,
    msg: Message,
) -> Element<'a, Message> {
    let tone = if active {
        ButtonTone::Primary
    } else {
        ButtonTone::Neutral
    };
    let fg = if active {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };
    theme::arrow_cursor(
        button(
            row![
                render_icon(icon, 13.0, fg),
                text(label).size(theme::FONT_XS).color(fg),
            ]
            .spacing(theme::SPACE_1)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([4.0, 8.0]))
        .style(theme::button_style(tone))
        .on_press(msg),
    )
}

fn view_stage_hud_bar(state: &AppState) -> Element<'_, Message> {
    let zoom_label = |z: u8| match z {
        0 => "Fit",
        2 => "2×",
        4 => "4×",
        _ => "8×",
    };

    let mut zoom_row = row![].spacing(2.0).align_y(Vertical::Center);
    for z in ZOOM_STEPS {
        let active = state.zoom_level == z;
        zoom_row = zoom_row.push(theme::arrow_cursor(
            button(
                text(zoom_label(z)).size(theme::FONT_XS).color(if active {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                }),
            )
            .padding(Padding::from([4.0, 7.0]))
            .style(theme::button_style(if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            }))
            .on_press(Message::SetZoomLevel(z)),
        ));
    }

    let pill_bar = row![
        zoom_row,
        container(rule::vertical(1).style(theme::hairline_rule))
            .height(Length::Fixed(18.0)),
        hud_pill(
            StudioIcon::Mirror,
            "Mirror",
            state.overlays.mirror_horizontal,
            Message::ToggleMirror,
        ),
        hud_pill(
            StudioIcon::Crop16x9,
            "16:9",
            state.overlays.show_crop_16x9,
            Message::ToggleCrop16x9,
        ),
        hud_pill(
            StudioIcon::GridThirds,
            "Grid",
            state.overlays.show_thirds,
            Message::ToggleThirds,
        ),
        hud_pill(
            StudioIcon::Histogram,
            "Hist",
            state.overlays.show_histogram,
            Message::ToggleHistogram,
        ),
        hud_pill(
            StudioIcon::Zebras,
            "Zebras",
            state.overlays.show_zebras,
            Message::ToggleZebras,
        ),
        hud_pill(
            StudioIcon::Peaking,
            "Peaking",
            state.overlays.show_peaking,
            Message::TogglePeaking,
        ),
        hud_pill(
            StudioIcon::Ghost,
            "Ghost",
            state.ghost_source.is_some() && state.ghost_opacity > 0,
            Message::ToggleGhostOverlay,
        ),
    ]
    .height(Length::Shrink)
    .spacing(theme::SPACE_1)
    .align_y(Alignment::Center);

    container(
        container(pill_bar)
            .height(Length::Shrink)
            .padding(Padding::from([4.0, 6.0]))
            .style(theme::chip_style(theme::BG_SURFACE, theme::BORDER_SUBTLE)),
    )
    .width(Length::Fill)
    .height(Length::Shrink)
    .padding(Padding {
        top: 0.0,
        right: theme::SPACE_4,
        bottom: theme::SPACE_2,
        left: theme::SPACE_4,
    })
    .align_x(Horizontal::Center)
    .style(theme::canvas_stage)
    .into()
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
            bottom: theme::SPACE_2,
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

    let (pw_text, pw_bg, pw_border, pw_color) = if state.runtime.reconnecting {
        (
            "PipeWire Slate · Reconnecting".to_owned(),
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
        )
    } else if state.webcam.enabled && state.webcam_mode == WebcamOutputMode::Privacy {
        (
            "PipeWire Privacy Slate".to_owned(),
            theme::ACCENT_REC_BG,
            theme::ACCENT_REC_BORDER,
            theme::ACCENT_REC_TEXT,
        )
    } else if state.webcam.enabled && state.webcam_mode == WebcamOutputMode::Frozen {
        (
            "PipeWire Frozen".to_owned(),
            theme::ACCENT_PRIMARY_BG,
            theme::ACCENT_PRIMARY_BORDER,
            theme::TEXT_PRIMARY,
        )
    } else if state.webcam.streaming {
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
    let ctx = state.mode_context();
    let content = column![
        view_presets_strip(state),
        rule::horizontal(1).style(theme::hairline_rule),
        view_exposure_section(state, &ctx),
        rule::horizontal(1).style(theme::hairline_rule),
        view_lens_section(state, &ctx),
        rule::horizontal(1).style(theme::hairline_rule),
        view_saves_and_storage_section(state),
        rule::horizontal(1).style(theme::hairline_rule),
        view_advanced_section(state),
    ]
    .spacing(theme::SPACE_3)
    .padding(Padding {
        top: theme::SPACE_3,
        right: theme::SPACE_3 + SCROLLBAR_HIT_WIDTH,
        bottom: theme::SPACE_4,
        left: theme::SPACE_3,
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

fn collapsible_header(
    title: &'static str,
    expanded: bool,
    on_toggle: Message,
) -> Element<'static, Message> {
    let icon = if expanded {
        StudioIcon::ChevronDown
    } else {
        StudioIcon::ChevronRight
    };
    theme::arrow_cursor(
        button(
            row![
                render_icon(icon, 13.0, theme::TEXT_MUTED),
                text(title).size(theme::FONT_XS).color(theme::TEXT_MUTED),
                space::horizontal(),
            ]
            .spacing(theme::SPACE_1)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding(Padding::from([3.0, 2.0]))
        .style(theme::button_style(ButtonTone::Subtle))
        .on_press(on_toggle),
    )
}

fn view_presets_strip(state: &AppState) -> Element<'_, Message> {
    let mut pills = row![].spacing(theme::SPACE_1).align_y(Vertical::Center);
    for (idx, preset) in state.presets.iter().enumerate() {
        let active = state.active_preset.as_deref() == Some(preset.name.as_str());
        pills = pills.push(theme::arrow_cursor(
            button(
                text(preset.name.clone())
                    .size(theme::FONT_XS)
                    .color(if active {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    }),
            )
            .padding(Padding::from([4.0, 8.0]))
            .style(theme::button_style(if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            }))
            .on_press(Message::ApplyPreset(idx)),
        ));
    }

    let header = row![
        section_header("QUICK PRESETS"),
        space::horizontal(),
        theme::arrow_cursor(
            button(text("+ Save").size(theme::FONT_XS).color(theme::TEXT_SECONDARY))
                .padding(Padding::from([3.0, 7.0]))
                .style(theme::button_style(ButtonTone::Subtle))
                .on_press(Message::TogglePresetSave),
        ),
    ]
    .align_y(Vertical::Center);

    let scroller = scrollable(pills)
        .direction(Direction::Horizontal(
            Scrollbar::new().width(0).scroller_width(0),
        ))
        .width(Length::Fill);

    let mut col = column![header, scroller].spacing(theme::SPACE_1);
    if let Some(draft) = state.preset_draft.as_deref() {
        let input = text_input("Preset name…", draft)
            .size(theme::FONT_SM)
            .padding(Padding::from([5.0, 8.0]))
            .on_input(Message::PresetNameChanged)
            .on_submit(Message::SaveCurrentPreset);
        let save = studio_button(
            "Save",
            ButtonTone::Primary,
            (!draft.trim().is_empty()).then_some(Message::SaveCurrentPreset),
        );
        col = col.push(row![input, save].spacing(theme::SPACE_1).align_y(Alignment::Center));
    }
    col.into()
}

fn view_exposure_section<'a>(
    state: &'a AppState,
    ctx: &CameraModeContext,
) -> Element<'a, Message> {
    let mut col = column![section_header("EXPOSURE & COLOR")].spacing(theme::SPACE_2);

    // Program segmented bar (M | A | S | P)
    if let Some(desc) = state.prop_desc(DevicePropCode::EXPOSURE_PROGRAM_MODE) {
        let opts = build_program_bar_options(desc);
        if !opts.is_empty() {
            col = col.push(labeled_block(
                "Program",
                segmented_visual_bar(
                    &opts,
                    &desc.current_value,
                    |v| Message::SetPropValue(DevicePropCode::EXPOSURE_PROGRAM_MODE, v),
                    true,
                ),
            ));
        }
    }

    // Metering segmented bar
    if let Some(desc) = state.prop_desc(DevicePropCode::EXPOSURE_METERING_MODE) {
        let opts = build_metering_bar_options(desc);
        if !opts.is_empty() {
            col = col.push(labeled_block(
                "Metering",
                segmented_visual_bar(
                    &opts,
                    &desc.current_value,
                    |v| Message::SetPropValue(DevicePropCode::EXPOSURE_METERING_MODE, v),
                    true,
                ),
            ));
        }
    }

    // ISO + Auto ISO pill + advisory
    col = col.push(view_iso_control(state, ctx));

    // Shutter & Aperture
    col = col.push(view_picker_row(
        state,
        "Shutter",
        DevicePropCode::EXPOSURE_TIME,
        OpenPickerId::Shutter,
        ctx,
    ));
    col = col.push(view_picker_row(
        state,
        "Aperture",
        DevicePropCode::F_NUMBER,
        OpenPickerId::Aperture,
        ctx,
    ));

    // Exp Comp + 0 EV reset badge + advisory
    col = col.push(view_exp_comp_control(state, ctx));

    // White Balance + auto-revealed Kelvin slider
    col = col.push(view_picker_row(
        state,
        "White Balance",
        DevicePropCode::WHITE_BALANCE,
        OpenPickerId::WhiteBalance,
        ctx,
    ));
    let wb_is_kelvin = state
        .prop_desc(DevicePropCode::WHITE_BALANCE)
        .and_then(|d| d.current_value.as_u64())
        == Some(0x8012);
    if wb_is_kelvin {
        col = col.push(view_color_temp_slider(state));
    }

    // Picture Control
    col = col.push(view_picker_row(
        state,
        "Picture Ctrl",
        nikon::ACTIVE_PIC_CTRL_ITEM,
        OpenPickerId::PictureControl,
        ctx,
    ));

    col.into()
}

fn view_iso_control<'a>(state: &'a AppState, ctx: &CameraModeContext) -> Element<'a, Message> {
    let auto_on = state
        .prop_desc(nikon::ISO_AUTO)
        .and_then(|d| d.current_value.as_u64())
        .is_some_and(|v| v != 0);

    let iso_picker = view_rich_prop_control(
        state,
        DevicePropCode::EXPOSURE_INDEX,
        OpenPickerId::Iso,
    );
    let auto_pill = theme::arrow_cursor(
        button(
            text(if auto_on { "Auto On" } else { "Auto ISO" })
                .size(theme::FONT_XS)
                .color(if auto_on {
                    theme::ACCENT_WARN_TEXT
                } else {
                    theme::TEXT_SECONDARY
                }),
        )
        .padding(Padding::from([7.0, 8.0]))
        .style(theme::button_style(if auto_on {
            ButtonTone::Primary
        } else {
            ButtonTone::Neutral
        }))
        .on_press_maybe(state.is_connected().then_some(Message::ToggleAutoIso)),
    );

    let mut block = column![
        row![
            text("ISO")
                .size(theme::FONT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(82.0))
                .align_x(Horizontal::Right),
            row![iso_picker, auto_pill]
                .spacing(theme::SPACE_1)
                .width(Length::Fill)
                .align_y(Alignment::Start),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(theme::SPACE_1);

    if let Some(adv) = evaluate_control_advisory(DevicePropCode::EXPOSURE_INDEX, ctx) {
        block = block.push(advisory_banner(&adv));
    }
    block.into()
}

fn view_exp_comp_control<'a>(
    state: &'a AppState,
    ctx: &CameraModeContext,
) -> Element<'a, Message> {
    let non_zero = state
        .prop_desc(DevicePropCode::EXPOSURE_BIAS_COMPENSATION)
        .and_then(|d| d.current_value.as_i64())
        .is_some_and(|v| v != 0);

    let picker = view_rich_prop_control(
        state,
        DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
        OpenPickerId::ExpComp,
    );
    let mut ctrl = row![picker]
        .spacing(theme::SPACE_1)
        .width(Length::Fill)
        .align_y(Alignment::Start);
    if non_zero {
        ctrl = ctrl.push(theme::arrow_cursor(
            button(
                text("0 EV")
                    .size(theme::FONT_XS)
                    .color(theme::ACCENT_WARN_TEXT),
            )
            .padding(Padding::from([7.0, 8.0]))
            .style(theme::button_style(ButtonTone::Neutral))
            .on_press(Message::ResetExpComp),
        ));
    }

    let mut block = column![
        row![
            text("Exp Comp")
                .size(theme::FONT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(82.0))
                .align_x(Horizontal::Right),
            ctrl,
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(theme::SPACE_1);

    if let Some(adv) = evaluate_control_advisory(DevicePropCode::EXPOSURE_BIAS_COMPENSATION, ctx) {
        block = block.push(advisory_banner(&adv));
    }
    block.into()
}

fn view_color_temp_slider(state: &AppState) -> Element<'_, Message> {
    let k = state.color_temp_draft;
    let kelvin_slider = theme::arrow_cursor(
        slider(
            DEMO_WB_COLOR_TEMP_MIN..=DEMO_WB_COLOR_TEMP_MAX,
            f32::from(k),
            |v| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let rounded = (v / 10.0).round() as u16 * 10;
                Message::ColorTempSliderChanged(rounded.clamp(2500, 10000))
            },
        )
        .step(10.0_f32)
        .on_release(Message::ColorTempSliderReleased)
        .style(theme::slider_style)
        .width(Length::Fill),
    );

    let mut chips = row![].spacing(theme::SPACE_1).width(Length::Fill);
    for preset_k in COLOR_TEMP_PRESETS {
        let active = k == preset_k;
        chips = chips.push(theme::arrow_cursor(
            button(
                container(
                    text(format!("{preset_k}K"))
                        .size(theme::FONT_XS)
                        .color(if active {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_SECONDARY
                        }),
                )
                .width(Length::Fill)
                .align_x(Alignment::Center),
            )
            .width(Length::FillPortion(1))
            .padding(Padding::from([4.0, 4.0]))
            .style(theme::button_style(if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            }))
            .on_press(Message::SetPropValue(
                nikon::WB_COLOR_TEMP,
                PropValue::UInt16(preset_k),
            )),
        ));
    }

    container(
        column![
            row![
                text("Color Temp")
                    .size(theme::FONT_XS)
                    .color(theme::TEXT_SECONDARY),
                space::horizontal(),
                text(format!("{k} K"))
                    .size(theme::FONT_XS)
                    .color(theme::TEXT_PRIMARY),
            ],
            kelvin_slider,
            chips,
        ]
        .spacing(theme::SPACE_1),
    )
    .width(Length::Fill)
    .padding(Padding::from([8.0, 10.0]))
    .style(theme::chip_style(theme::BG_ELEVATED, theme::BORDER_SUBTLE))
    .into()
}

fn view_picker_row<'a>(
    state: &'a AppState,
    label: &'static str,
    code: DevicePropCode,
    picker_id: OpenPickerId,
    ctx: &CameraModeContext,
) -> Element<'a, Message> {
    let mut block = column![
        row![
            text(label)
                .size(theme::FONT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(82.0))
                .align_x(Horizontal::Right),
            view_rich_prop_control(state, code, picker_id),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Start),
    ]
    .spacing(theme::SPACE_1);

    if let Some(adv) = evaluate_control_advisory(code, ctx) {
        block = block.push(advisory_banner(&adv));
    }
    block.into()
}

fn view_rich_prop_control(
    state: &AppState,
    code: DevicePropCode,
    picker_id: OpenPickerId,
) -> Element<'_, Message> {
    let Some(desc) = state.prop_desc(code) else {
        return container(text("—").size(theme::FONT_SM).color(theme::TEXT_MUTED))
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::chip_style(theme::BG_SURFACE, theme::BORDER_SUBTLE))
            .into();
    };

    let current_label = format_prop_value(code, &desc.current_value);
    let current_icon = icon_for_prop_value(code, &desc.current_value);
    let options = build_rich_options(desc);

    if desc.access == PropAccess::ReadWrite
        && !options.is_empty()
        && is_prop_value_writable(code, &desc.current_value)
    {
        rich_visual_picker(
            picker_id,
            state.open_picker == Some(picker_id),
            current_label,
            current_icon,
            &options,
            Message::TogglePicker,
            move |val| Message::SetPropValue(code, val),
        )
    } else {
        let mut content = row![].spacing(theme::SPACE_2).align_y(Vertical::Center);
        if let Some(icon) = current_icon {
            content = content.push(render_icon(icon, 15.0, theme::TEXT_SECONDARY));
        }
        content = content.push(
            text(current_label)
                .size(theme::FONT_SM)
                .color(theme::TEXT_PRIMARY),
        );
        container(content)
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::chip_style(theme::BG_ELEVATED, theme::BORDER_SUBTLE))
            .into()
    }
}

fn labeled_block<'a>(label: &'static str, body: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(label)
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY),
        body,
    ]
    .spacing(theme::SPACE_1)
    .width(Length::Fill)
    .into()
}

fn build_program_bar_options(desc: &DevicePropDesc) -> Vec<RichOption> {
    const ORDER: [(u16, &str); 4] = [
        (0x0001, "M"),
        (0x0003, "A"),
        (0x0004, "S"),
        (0x0002, "P"),
    ];
    ORDER
        .iter()
        .filter_map(|&(raw, short)| {
            let val = PropValue::UInt16(raw);
            let exists = match &desc.form {
                PropForm::Enum(items) => items.iter().any(|i| i.as_u64() == Some(u64::from(raw))),
                _ => true,
            };
            exists.then(|| RichOption {
                description: prop_option_explainer(desc.code, &val),
                icon: None,
                value: val,
                label: short.to_owned(),
            })
        })
        .collect()
}

fn build_metering_bar_options(desc: &DevicePropDesc) -> Vec<RichOption> {
    const ORDER: [(u16, &str); 4] = [
        (0x0003, "Matrix"),
        (0x0002, "Center"),
        (0x0004, "Spot"),
        (0x8010, "High"),
    ];
    ORDER
        .iter()
        .filter_map(|&(raw, short)| {
            let val = PropValue::UInt16(raw);
            let exists = match &desc.form {
                PropForm::Enum(items) => items.iter().any(|i| i.as_u64() == Some(u64::from(raw))),
                _ => true,
            };
            exists.then(|| RichOption {
                description: prop_option_explainer(desc.code, &val),
                icon: icon_for_prop_value(desc.code, &val),
                value: val,
                label: short.to_owned(),
            })
        })
        .collect()
}

fn build_rich_options(desc: &DevicePropDesc) -> Vec<RichOption> {
    match &desc.form {
        PropForm::Enum(items) => items
            .iter()
            .filter(|val| is_prop_value_writable(desc.code, val))
            .map(|val| RichOption {
                value: val.clone(),
                label: format_prop_value(desc.code, val),
                description: prop_option_explainer(desc.code, val),
                icon: icon_for_prop_value(desc.code, val),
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
) -> Vec<RichOption> {
    let (Some(start), Some(end), Some(stride)) = (min.as_i64(), max.as_i64(), step.as_i64()) else {
        return Vec::new();
    };
    if stride <= 0 || end < start {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = start;
    while cur <= end && out.len() < max_items {
        let Ok(value) = PropValue::from_i64_for_type(data_type, cur) else {
            return Vec::new();
        };
        if is_prop_value_writable(code, &value) {
            out.push(RichOption {
                label: format_prop_value(code, &value),
                description: prop_option_explainer(code, &value),
                icon: icon_for_prop_value(code, &value),
                value,
            });
        }
        let Some(next) = cur.checked_add(stride) else {
            break;
        };
        cur = next;
    }
    out
}

fn view_lens_section<'a>(state: &'a AppState, ctx: &CameraModeContext) -> Element<'a, Message> {
    let connected = state.is_connected();
    let caf_btn = wide_button(
        if state.runtime.continuous_af {
            "Continuous AF On"
        } else {
            "Continuous AF"
        },
        if state.runtime.continuous_af {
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

    column![
        section_header("LENS & FOCUS"),
        caf_btn,
        row![af_btn, cancel_af_btn]
            .spacing(theme::SPACE_2)
            .width(Length::Fill),
        view_focus_jog_block(state.focus_jog, connected),
        labeled_block("Zoom", view_zoom_pills(state.zoom_level, connected)),
        view_picker_row(
            state,
            "LV AF Mode",
            nikon::LIVE_VIEW_AF_FOCUS,
            OpenPickerId::LvAfMode,
            ctx,
        ),
        view_picker_row(
            state,
            "LV AF Area",
            nikon::LIVE_VIEW_AF_AREA,
            OpenPickerId::LvAfArea,
            ctx,
        ),
    ]
    .spacing(theme::SPACE_2)
    .into()
}

fn view_focus_jog_block<'a>(focus_jog: f32, connected: bool) -> Element<'a, Message> {
    let jog_slider = theme::arrow_cursor(
        slider(-1.0..=1.0, focus_jog, Message::FocusJogChanged)
            .step(0.02_f32)
            .on_release(Message::FocusJogReleased)
            .style(theme::slider_style)
            .width(Length::Fill),
    );
    let jog_row = row![
        theme::arrow_cursor(
            button(text("−").size(theme::FONT_SM).color(theme::TEXT_PRIMARY))
                .padding([4, 9])
                .style(theme::button_style(ButtonTone::Neutral))
                .on_press_maybe(
                    connected.then_some(Message::DriveLens(LensDriveDirection::Closer, 100))
                ),
        ),
        jog_slider,
        theme::arrow_cursor(
            button(text("+").size(theme::FONT_SM).color(theme::TEXT_PRIMARY))
                .padding([4, 9])
                .style(theme::button_style(ButtonTone::Neutral))
                .on_press_maybe(
                    connected.then_some(Message::DriveLens(LensDriveDirection::Farther, 100))
                ),
        ),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center);

    column![
        jog_row,
        text("Near ◄── Jog Focus ──► Far")
            .size(theme::FONT_XS)
            .color(theme::TEXT_MUTED)
            .width(Length::Fill)
            .align_x(Horizontal::Center),
    ]
    .spacing(2.0)
    .into()
}

fn view_zoom_pills<'a>(zoom_level: u8, connected: bool) -> Element<'a, Message> {
    let mut zoom_pills = row![].spacing(theme::SPACE_1).width(Length::Fill);
    for (z, label) in [(0u8, "Fit"), (2, "2×"), (4, "4×"), (7, "8×")] {
        let active = zoom_level == z;
        zoom_pills = zoom_pills.push(theme::arrow_cursor(
            button(
                container(text(label).size(theme::FONT_XS).color(if active {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                }))
                .width(Length::Fill)
                .align_x(Alignment::Center),
            )
            .width(Length::FillPortion(1))
            .padding(Padding::from([5.0, 6.0]))
            .style(theme::button_style(if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            }))
            .on_press_maybe(connected.then_some(Message::SetZoomLevel(z))),
        ));
    }
    zoom_pills.into()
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

fn view_saves_and_storage_section(state: &AppState) -> Element<'_, Message> {
    let mut col = column![collapsible_header(
        "SAVES & CARD STORAGE",
        state.sections.saves_expanded,
        Message::ToggleSavesSection,
    )]
    .spacing(theme::SPACE_2);

    if !state.sections.saves_expanded {
        return col.into();
    }

    let connected = state.is_connected();
    let mut action_row = row![
        icon_button(
            StudioIcon::Folder,
            "Open Folder",
            ButtonTone::Neutral,
            Some(Message::OpenSavesFolder),
            13.0,
        ),
        space::horizontal(),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center);
    if state.ghost_source.is_some() {
        action_row = action_row.push(studio_button(
            "Clear Ghost",
            ButtonTone::Neutral,
            Some(Message::ClearGhost),
        ));
    }
    col = col.push(action_row);

    if !state.local_saves.is_empty() {
        col = col.push(view_local_saves_list(state));
    }

    if state.storages.is_empty() {
        col = col.push(
            text(if connected {
                "No storage media reported"
            } else {
                "Connect a camera to inspect card storage"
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
        col = col.push(
            row![
                collapsible_header(
                    "CARD FILES",
                    state.sections.card_files_expanded,
                    Message::ToggleCardFilesSection,
                ),
                theme::arrow_cursor(
                    button(
                        text("Refresh")
                            .size(theme::FONT_XS)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .padding([3, 8])
                    .style(theme::button_style(ButtonTone::Subtle))
                    .on_press_maybe(connected.then_some(Message::RefreshStorage)),
                ),
            ]
            .align_y(Alignment::Center),
        );
        if state.sections.card_files_expanded {
            for item in &state.captures {
                col = col.push(view_capture_row(item));
            }
        }
    }

    col.into()
}

fn view_local_saves_list(state: &AppState) -> Element<'_, Message> {
    let mut list = column![
        text("LOCAL SNAPSHOTS")
            .size(theme::FONT_XS)
            .color(theme::TEXT_MUTED),
    ]
    .spacing(theme::SPACE_1);

    for (idx, save) in state.local_saves.iter().enumerate() {
        let is_pinned = state.ghost_source.as_deref() == Some(save.filename.as_str());
        let pin_btn = icon_button(
            StudioIcon::Ghost,
            if is_pinned { "Pinned" } else { "Pin Ghost" },
            if is_pinned {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            },
            Some(Message::PinGhost(idx)),
            12.0,
        );
        let dims = format!("{}×{}", save.width, save.height);
        list = list.push(
            row![
                column![
                    text(save.filename.clone())
                        .size(theme::FONT_XS)
                        .color(theme::TEXT_PRIMARY),
                    text(dims).size(theme::FONT_XS).color(theme::TEXT_MUTED),
                ]
                .spacing(1.0)
                .width(Length::Fill),
                pin_btn,
            ]
            .spacing(theme::SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    list.into()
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

fn view_advanced_section(state: &AppState) -> Element<'_, Message> {
    let mut col = column![collapsible_header(
        "ADVANCED",
        state.sections.advanced_expanded,
        Message::ToggleAdvancedSection,
    )]
    .spacing(theme::SPACE_2);

    if !state.sections.advanced_expanded {
        return col.into();
    }

    col = col
        .push(view_trim_controls(state))
        .push(rule::horizontal(1).style(theme::hairline_rule))
        .push(view_sequence_controls(state))
        .push(rule::horizontal(1).style(theme::hairline_rule))
        .push(view_resilience_controls(state));

    col.into()
}

fn trim_slider_row(
    label: &'static str,
    val: i8,
    on_change: impl Fn(i8) -> Message + 'static,
) -> Element<'static, Message> {
    row![
        text(label)
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(68.0)),
        theme::arrow_cursor(
            slider(-50.0..=50.0, f32::from(val), move |v| {
                #[allow(clippy::cast_possible_truncation)]
                let rounded = v.round() as i8;
                on_change(rounded.clamp(-50, 50))
            })
            .step(1.0_f32)
            .style(theme::slider_style)
            .width(Length::Fill),
        ),
        text(format!("{val:+}"))
            .size(theme::FONT_XS)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fixed(30.0))
            .align_x(Horizontal::Right),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

fn view_trim_controls(state: &AppState) -> Element<'_, Message> {
    column![
        section_header("STREAM TRIM"),
        trim_slider_row(
            "Brightness",
            state.trim.brightness,
            Message::TrimBrightnessChanged,
        ),
        trim_slider_row("Contrast", state.trim.contrast, Message::TrimContrastChanged),
        trim_slider_row("Warmth", state.trim.warmth, Message::TrimWarmthChanged),
        row![
            icon_button(
                StudioIcon::Eyedropper,
                if state.click_mode == StageClickMode::WbEyedropper {
                    "Click Neutral…"
                } else {
                    "WB Eyedropper"
                },
                if state.click_mode == StageClickMode::WbEyedropper {
                    ButtonTone::Primary
                } else {
                    ButtonTone::Neutral
                },
                Some(Message::ToggleWbEyedropper),
                13.0,
            ),
            space::horizontal(),
            studio_button(
                "Reset Trim",
                ButtonTone::Neutral,
                (!state.trim.is_identity()).then_some(Message::ResetTrim),
            ),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(theme::SPACE_1)
    .into()
}

fn sequence_slider_row(
    label: &'static str,
    range: std::ops::RangeInclusive<f32>,
    value: u16,
    step: f32,
    suffix: &'static str,
    on_change: impl Fn(u16) -> Message + 'static,
) -> Element<'static, Message> {
    row![
        text(label)
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(52.0)),
        theme::arrow_cursor(
            slider(range, f32::from(value), move |v| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                on_change(v.round() as u16)
            })
            .step(step)
            .style(theme::slider_style)
            .width(Length::Fill),
        ),
        text(format!("{value}{suffix}"))
            .size(theme::FONT_XS)
            .color(theme::TEXT_PRIMARY)
            .width(Length::Fixed(28.0))
            .align_x(Horizontal::Right),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

fn view_sequence_controls(state: &AppState) -> Element<'_, Message> {
    let connected = state.is_connected();
    let target_row = row![
        text("Target")
            .size(theme::FONT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(52.0)),
        studio_button(
            "PC RAM",
            if state.sequence_target == CaptureTarget::PcRam {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            },
            Some(Message::SequenceTargetChanged(CaptureTarget::PcRam)),
        ),
        studio_button(
            "Card",
            if state.sequence_target == CaptureTarget::Card {
                ButtonTone::Primary
            } else {
                ButtonTone::Neutral
            },
            Some(Message::SequenceTargetChanged(CaptureTarget::Card)),
        ),
    ]
    .spacing(theme::SPACE_1)
    .align_y(Alignment::Center);

    let footer: Element<'_, Message> = state.sequence_progress.as_ref().map_or_else(
        || {
            row![
                wide_button(
                    "Focus Stack",
                    ButtonTone::Neutral,
                    theme::FONT_XS,
                    [5, 6],
                    connected.then_some(Message::StartFocusStack),
                ),
                wide_button(
                    "Intervalometer",
                    ButtonTone::Neutral,
                    theme::FONT_XS,
                    [5, 6],
                    connected.then_some(Message::StartIntervalometer),
                ),
            ]
            .spacing(theme::SPACE_1)
            .into()
        },
        view_sequence_progress,
    );

    column![
        section_header("FOCUS STACK & INTERVALOMETER"),
        sequence_slider_row(
            "Shots",
            1.0..=30.0,
            state.sequence_shots,
            1.0_f32,
            "",
            Message::SequenceShotsChanged,
        ),
        sequence_slider_row(
            "Step",
            5.0..=300.0,
            state.sequence_focus_step,
            5.0_f32,
            "",
            Message::SequenceStepChanged,
        ),
        sequence_slider_row(
            "Interval",
            1.0..=60.0,
            state.sequence_interval_secs,
            1.0_f32,
            "s",
            Message::SequenceIntervalChanged,
        ),
        target_row,
        footer,
    ]
    .spacing(theme::SPACE_1)
    .into()
}

fn view_sequence_progress(progress: &SequenceProgress) -> Element<'_, Message> {
    let frac = if progress.total == 0 {
        0.0
    } else {
        f32::from(progress.completed) / f32::from(progress.total)
    };
    let done_units = used_percent_units(frac).max(1);
    let rem_units = 100u16.saturating_sub(done_units).max(1);
    column![
        text(progress.label.clone())
            .size(theme::FONT_XS)
            .color(theme::TEXT_PRIMARY),
        container(
            row![
                container(space::horizontal())
                    .width(Length::FillPortion(done_units))
                    .height(Length::Fixed(4.0))
                    .style(theme::bar_fill(theme::ACCENT_LIVE_BORDER)),
                container(space::horizontal())
                    .width(Length::FillPortion(rem_units))
                    .height(Length::Fixed(4.0)),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(4.0))
        .style(theme::bar_track),
        wide_button(
            "Stop Sequence",
            ButtonTone::RecordActive,
            theme::FONT_SM,
            [5, 8],
            Some(Message::CancelSequence),
        ),
    ]
    .spacing(theme::SPACE_1)
    .into()
}

fn resilience_toggle(label: &'static str, active: bool, msg: Message) -> Element<'static, Message> {
    theme::arrow_cursor(
        button(
            row![
                text(label)
                    .size(theme::FONT_XS)
                    .color(theme::TEXT_SECONDARY),
                space::horizontal(),
                text(if active { "On" } else { "Off" })
                    .size(theme::FONT_XS)
                    .color(if active {
                        theme::ACCENT_LIVE_TEXT
                    } else {
                        theme::TEXT_MUTED
                    }),
            ]
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding(Padding::from([5.0, 8.0]))
        .style(theme::button_style(if active {
            ButtonTone::LiveActive
        } else {
            ButtonTone::Neutral
        }))
        .on_press(msg),
    )
}

fn view_resilience_controls(state: &AppState) -> Element<'_, Message> {
    column![
        section_header("STARTUP & RESILIENCE"),
        resilience_toggle(
            "Auto-enable PW Webcam on launch",
            state.auto_start_webcam,
            Message::ToggleAutoStartWebcam,
        ),
        resilience_toggle(
            "Keep Live View awake",
            state.resilience.keep_lv_awake,
            Message::ToggleKeepLvAwake,
        ),
        resilience_toggle(
            "Auto-reconnect USB",
            state.resilience.auto_reconnect,
            Message::ToggleAutoReconnect,
        ),
    ]
    .spacing(theme::SPACE_1)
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

    fn key_press(key: Key) -> keyboard::Event {
        keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }
    }

    #[test]
    fn demo_state_initializes_with_17_props_histogram_and_overlays() {
        let state = AppState::demo();
        assert!(state.is_connected());
        assert!(state.is_live_view_active());
        assert!(state.webcam.enabled);
        assert!(state.webcam.streaming);
        assert_eq!(state.frame_width, demo::DEMO_WIDTH);
        assert_eq!(state.frame_height, demo::DEMO_HEIGHT);
        assert_eq!(state.props.len(), 17);
        assert!(state.histogram.is_some());
        assert!(state.overlays.show_histogram);
        assert!(!state.overlays.show_crop_16x9);
        assert_eq!(state.storages.len(), 2);
        assert_eq!(state.captures.len(), 4);
        assert_eq!(state.health_status().0, "Nikon D850 · V1.31 · 84%");
        assert!(!state.health_status().1);
        assert!(state.runtime.continuous_af);
        assert!(!state.persist_enabled);
        assert!(demo::demo_histogram().max_bin > 0);
    }

    #[test]
    fn focus_jog_release_resets_velocity_to_zero() {
        let mut state = AppState::default();
        state.apply_worker_event(WorkerEvent::Connected(Box::new(demo::demo_snapshot())));
        let (cmds, _) = state.reduce(&Message::FocusJogChanged(0.6));
        assert!((state.focus_jog - 0.6).abs() < 0.001);
        assert_eq!(cmds, vec![WorkerCmd::SetFocusJog(0.6)]);

        let (release_cmds, _) = state.reduce(&Message::FocusJogReleased);
        assert!(state.focus_jog.abs() < f32::EPSILON);
        assert_eq!(release_cmds, vec![WorkerCmd::SetFocusJog(0.0)]);
    }

    #[test]
    fn keyboard_shortcuts_dispatch_and_escape_closes_picker() {
        let mut state = AppState::default();
        state.apply_worker_event(WorkerEvent::Connected(Box::new(demo::demo_snapshot())));
        state.phase = CameraPhase::LiveView;

        // Open picker then press Escape -> closes picker first without cancelling AF.
        state.open_picker = Some(OpenPickerId::Iso);
        let (esc_cmds, _) = state.reduce(&Message::KeyEvent(key_press(Key::Named(Named::Escape))));
        assert_eq!(state.open_picker, None);
        assert_eq!(esc_cmds, [] as [WorkerCmd; 0]);

        // Shortcuts dispatch cleanly.
        let (f_cmds, _) = state.reduce(&Message::KeyEvent(key_press(Key::Character("f".into()))));
        assert_eq!(f_cmds, vec![WorkerCmd::Autofocus]);

        let (s_cmds, _) = state.reduce(&Message::KeyEvent(key_press(Key::Character("s".into()))));
        assert_eq!(s_cmds, vec![WorkerCmd::TakeSnapshot]);

        let (z_cmds, _) = state.reduce(&Message::KeyEvent(key_press(Key::Character("z".into()))));
        assert_eq!(z_cmds, vec![WorkerCmd::SetLiveViewZoom(2)]);
        assert_eq!(state.zoom_level, 2);

        let _ = state.reduce(&Message::KeyEvent(key_press(Key::Character("g".into()))));
        assert!(state.overlays.show_thirds);

        let _ = state.reduce(&Message::KeyEvent(key_press(Key::Character("p".into()))));
        assert!(state.overlays.show_peaking);

        // With webcam off, 'm' toggles mirror.
        let _ = state.reduce(&Message::KeyEvent(key_press(Key::Character("m".into()))));
        assert!(state.overlays.mirror_horizontal);

        // With webcam on, 'm' cycles Freeze -> Privacy -> Live.
        state.webcam.enabled = true;
        let (m1, _) = state.reduce(&Message::KeyEvent(key_press(Key::Character("m".into()))));
        assert_eq!(m1, vec![WorkerCmd::SetWebcamOutputMode(WebcamOutputMode::Frozen)]);
        let (m2, _) = state.reduce(&Message::KeyEvent(key_press(Key::Character("m".into()))));
        assert_eq!(m2, vec![WorkerCmd::SetWebcamOutputMode(WebcamOutputMode::Privacy)]);

        let (left_cmds, _) =
            state.reduce(&Message::KeyEvent(key_press(Key::Named(Named::ArrowLeft))));
        assert_eq!(
            left_cmds,
            vec![WorkerCmd::DriveLens {
                direction: LensDriveDirection::Closer,
                step: FINE_KEY_NUDGE_STEP,
            }]
        );
        let (right_cmds, _) =
            state.reduce(&Message::KeyEvent(key_press(Key::Character("]".into()))));
        assert_eq!(
            right_cmds,
            vec![WorkerCmd::DriveLens {
                direction: LensDriveDirection::Farther,
                step: FINE_KEY_NUDGE_STEP,
            }]
        );

        // Suppressed while typing a preset name (except Escape).
        state.preset_draft = Some(String::new());
        let (suppressed, _) =
            state.reduce(&Message::KeyEvent(key_press(Key::Character("f".into()))));
        assert_eq!(suppressed, [] as [WorkerCmd; 0]);
        let _ = state.reduce(&Message::KeyEvent(key_press(Key::Named(Named::Escape))));
        assert_eq!(state.preset_draft, None);
    }

    #[test]
    fn local_save_ghost_pinning_and_clear() {
        let mut state = AppState::default();
        let buf: Arc<[u8]> = Arc::from(vec![128u8; 4 * 4 * 4]);
        state.apply_worker_event(WorkerEvent::LocalSaveAdded {
            path: PathBuf::from("/tmp/snap.png"),
            filename: "snap.png".to_owned(),
            rgba: Arc::clone(&buf),
            width: 4,
            height: 4,
        });
        assert_eq!(state.local_saves.len(), 1);
        assert_eq!(state.ghost_source, None);

        let (pin_cmds, _) = state.reduce(&Message::PinGhost(0));
        assert_eq!(state.ghost_source.as_deref(), Some("snap.png"));
        assert!(state.ghost_opacity > 0);
        assert!(matches!(pin_cmds.first(), Some(WorkerCmd::SetGhostFrame(Some(_)))));

        let (clear_cmds, _) = state.reduce(&Message::ClearGhost);
        assert_eq!(state.ghost_source, None);
        assert!(matches!(clear_cmds.first(), Some(WorkerCmd::SetGhostFrame(None))));
    }

    #[test]
    fn reducer_emits_expected_worker_commands_and_updates_state() {
        let mut state = AppState::default();
        assert_eq!(
            state.reduce(&Message::RefreshCameras).0,
            vec![WorkerCmd::RefreshCameras]
        );
        assert_eq!(
            state.reduce(&Message::ToggleConnect).0,
            vec![WorkerCmd::Connect(CameraSelector::First)]
        );

        state.apply_worker_event(WorkerEvent::Connected(Box::new(demo::demo_snapshot())));
        assert!(state.is_connected());
        assert_eq!(state.battery_percent, Some(84));

        assert_eq!(
            state.reduce(&Message::ToggleLiveView).0,
            vec![WorkerCmd::StartLiveView(LiveViewSize::Xga)]
        );
        state.apply_worker_event(WorkerEvent::LiveViewState {
            active: true,
            size: LiveViewSize::Vga,
        });
        assert!(state.is_live_view_active());
        assert_eq!(state.lv_size, LvSizeOption(LiveViewSize::Vga));

        assert_eq!(
            state.reduce(&Message::ToggleWebcam).0,
            vec![WorkerCmd::SetWebcamEnabled(true)]
        );

        assert_eq!(
            state
                .reduce(&Message::SetPropValue(
                    DevicePropCode::EXPOSURE_INDEX,
                    PropValue::UInt16(1600),
                ))
                .0,
            vec![WorkerCmd::SetProperty {
                code: DevicePropCode::EXPOSURE_INDEX,
                value: PropValue::UInt16(1600),
            }]
        );
        assert_eq!(
            state
                .prop_desc(DevicePropCode::EXPOSURE_INDEX)
                .unwrap()
                .current_value,
            PropValue::UInt16(1600)
        );

        state.apply_worker_event(WorkerEvent::Disconnected);
        assert!(!state.is_connected());
        assert!(!state.is_live_view_active());
        assert_eq!(state.props, [] as [DevicePropDesc; 0]);
        assert_eq!(state.captures, [] as [CaptureItem; 0]);
    }

    #[test]
    fn filters_non_writable_mf_fixed_option_and_formats_counts() {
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
        let labels: Vec<String> = build_rich_options(&lv_af_desc)
            .into_iter()
            .map(|o| o.label)
            .collect();
        assert_eq!(labels, vec!["AF-S", "AF-F", "MF"]);
        assert_eq!(format_count(1428), "1,428");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }
}
