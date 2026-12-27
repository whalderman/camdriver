//! Command-line argument parsing and usage text for `camdriver`.

use std::path::PathBuf;

use camdriver_usb::CameraSelector;
use camdriver_v4l2::V4l2OutputSize;
use ptp_core::{DevicePropCode, LiveViewSize};

const MAX_LENS_DRIVE_STEP: u16 = 32_767;

/// Parsed top-level CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub selector: CameraSelector,
    pub command: Command,
}

/// Top-level subcommand and its parsed arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help(Option<HelpTopic>),
    List,
    Info,
    Props { all: bool },
    Get { prop: DevicePropCode },
    Set { prop: DevicePropCode, value: String },
    Reset { prop: DevicePropCode },
    Focus(FocusAction),
    Capture(CaptureOptions),
    Files(FilesOptions),
    Download(DownloadOptions),
    Delete { handle: u32 },
    Events(EventsOptions),
    Webcam(WebcamOptions),
    Daemon(DaemonOptions),
    InstallDesktop,
    InstallService,
}

/// Help topic corresponding to a subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    List,
    Info,
    Props,
    Get,
    Set,
    Reset,
    Focus,
    Capture,
    Files,
    Download,
    Delete,
    Events,
    Webcam,
    Daemon,
    InstallDesktop,
    InstallService,
}

/// Action for `camdriver focus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusAction {
    Auto,
    Cancel,
    Near { step: u16 },
    Far { step: u16 },
    Area { x: u32, y: u32 },
}

/// Destination for `camdriver capture`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaptureTarget {
    #[default]
    Sdram,
    Card,
}

/// Parsed options for `camdriver capture`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureOptions {
    pub target: CaptureTarget,
    pub out: Option<PathBuf>,
}

/// Parsed options for `camdriver files`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FilesOptions {
    pub storage_id: Option<u32>,
}

/// Parsed options for `camdriver download`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOptions {
    pub handle: u32,
    pub out: Option<PathBuf>,
    pub thumb: bool,
}

/// Parsed options for `camdriver events`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventsOptions {
    pub seconds: Option<u64>,
}

/// Parsed options for `camdriver webcam`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebcamOptions {
    pub fps: u32,
    pub size: LiveViewSize,
    pub max_frames: Option<u64>,
    pub continuous_af: bool,
}

impl Default for WebcamOptions {
    fn default() -> Self {
        Self {
            fps: 30,
            size: LiveViewSize::Xga,
            max_frames: None,
            continuous_af: false,
        }
    }
}

/// Parsed options for `camdriver daemon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonOptions {
    pub device: Option<PathBuf>,
    pub v4l2_size: V4l2OutputSize,
    pub continuous_af: bool,
}

impl Default for DaemonOptions {
    fn default() -> Self {
        Self {
            device: None,
            v4l2_size: V4l2OutputSize::Hd720p,
            continuous_af: true,
        }
    }
}

/// Parses command-line arguments (excluding `argv[0]`).
pub fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut selector = CameraSelector::First;
    let mut idx = 0usize;

    while let Some(arg) = args.get(idx) {
        if arg == "--camera" {
            let raw = args
                .get(idx + 1)
                .ok_or_else(|| "missing value for --camera (<serial|vid:pid|#index>)".to_owned())?;
            selector = parse_camera_selector(raw)?;
            idx += 2;
        } else if let Some(raw) = arg.strip_prefix("--camera=") {
            selector = parse_camera_selector(raw)?;
            idx += 1;
        } else if arg == "-h" || arg == "--help" {
            return Ok(Cli {
                selector,
                command: Command::Help(None),
            });
        } else {
            break;
        }
    }

    let Some(cmd_name) = args.get(idx).map(String::as_str) else {
        return Ok(Cli {
            selector,
            command: Command::Info,
        });
    };
    let rest = args.get(idx + 1..).unwrap_or(&[]);

    let command = match cmd_name {
        "help" => parse_help_args(rest)?,
        "list" => parse_no_args(rest, HelpTopic::List, Command::List)?,
        "info" => parse_no_args(rest, HelpTopic::Info, Command::Info)?,
        "props" => parse_props_args(rest)?,
        "get" => parse_single_prop_args(rest, HelpTopic::Get, |prop| Command::Get { prop })?,
        "reset" => parse_single_prop_args(rest, HelpTopic::Reset, |prop| Command::Reset { prop })?,
        "set" => parse_set_args(rest)?,
        "focus" => parse_focus_args(rest)?,
        "capture" => parse_capture_args(rest)?,
        "files" => parse_files_args(rest)?,
        "download" => parse_download_args(rest)?,
        "delete" => parse_delete_args(rest)?,
        "events" => parse_events_args(rest)?,
        "webcam" => parse_webcam_args(rest)?,
        "daemon" => parse_daemon_args(rest)?,
        "install-desktop" => {
            parse_no_args(rest, HelpTopic::InstallDesktop, Command::InstallDesktop)?
        }
        "install-service" => {
            parse_no_args(rest, HelpTopic::InstallService, Command::InstallService)?
        }
        other => {
            return Err(format!(
                "unknown command '{other}' (run `camdriver --help` for usage)"
            ));
        }
    };

    Ok(Cli { selector, command })
}

/// Parses a camera selector string via [`CameraSelector::parse`], accepting
/// an optional leading `#` for index selectors (e.g. `#0` -> `index:0`).
pub fn parse_camera_selector(raw: &str) -> Result<CameraSelector, String> {
    let trimmed = raw.trim();
    if let Some(index_part) = trimmed.strip_prefix('#') {
        if index_part.is_empty() {
            return Err("invalid camera selector '#': missing index".to_owned());
        }
        let normalized = format!("index:{index_part}");
        return CameraSelector::parse(&normalized).map_err(|err| err.to_string());
    }
    CameraSelector::parse(trimmed).map_err(|err| err.to_string())
}

/// Parses a property alias (e.g. `iso`, `shutter`, `lv-size`) or hexadecimal code (`0x500F`).
pub fn parse_prop_code(raw: &str) -> Result<DevicePropCode, String> {
    DevicePropCode::from_alias(raw).ok_or_else(|| {
        format!(
            "unknown property '{raw}' (use an alias such as iso, shutter, aperture, wb, exp-comp, lv-size, or a hex code like 0x500F)"
        )
    })
}

/// Parses a decimal or `0x`-prefixed hexadecimal `u32` identifier (object handle or storage ID).
pub fn parse_u32_id(raw: &str, label: &str) -> Result<u32, String> {
    let trimmed = raw.trim();
    let parsed = if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16)
    } else {
        trimmed.parse::<u32>()
    };
    parsed.map_err(|_| format!("invalid {label} '{raw}' (expected decimal or 0x... hex u32)"))
}

/// Parses a Live View size preset name (`xga`, `vga`, or `qvga`).
pub fn parse_lv_size(raw: &str) -> Result<LiveViewSize, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "xga" => Ok(LiveViewSize::Xga),
        "vga" => Ok(LiveViewSize::Vga),
        "qvga" => Ok(LiveViewSize::Qvga),
        other => Err(format!(
            "invalid --size value '{other}' (expected xga, vga, or qvga)"
        )),
    }
}

fn is_help_flag(arg: &str) -> bool {
    arg == "-h" || arg == "--help"
}

fn help_topic_from_name(name: &str) -> Option<HelpTopic> {
    match name {
        "list" => Some(HelpTopic::List),
        "info" => Some(HelpTopic::Info),
        "props" => Some(HelpTopic::Props),
        "get" => Some(HelpTopic::Get),
        "set" => Some(HelpTopic::Set),
        "reset" => Some(HelpTopic::Reset),
        "focus" => Some(HelpTopic::Focus),
        "capture" => Some(HelpTopic::Capture),
        "files" => Some(HelpTopic::Files),
        "download" => Some(HelpTopic::Download),
        "delete" => Some(HelpTopic::Delete),
        "events" => Some(HelpTopic::Events),
        "webcam" => Some(HelpTopic::Webcam),
        "daemon" => Some(HelpTopic::Daemon),
        "install-desktop" => Some(HelpTopic::InstallDesktop),
        "install-service" => Some(HelpTopic::InstallService),
        _ => None,
    }
}

fn parse_help_args(args: &[String]) -> Result<Command, String> {
    match args {
        [] => Ok(Command::Help(None)),
        [topic] => help_topic_from_name(topic)
            .map(|t| Command::Help(Some(t)))
            .ok_or_else(|| format!("unknown command '{topic}'")),
        _ => Err("help accepts at most one command name".to_owned()),
    }
}

fn parse_props_args(args: &[String]) -> Result<Command, String> {
    let mut all = false;
    for arg in args {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Props)));
        }
        if arg == "--all" {
            all = true;
        } else {
            return Err(format!("unknown props option '{arg}'"));
        }
    }
    Ok(Command::Props { all })
}

fn parse_no_args(args: &[String], topic: HelpTopic, cmd: Command) -> Result<Command, String> {
    if args.iter().any(|a| is_help_flag(a)) {
        return Ok(Command::Help(Some(topic)));
    }
    if let Some(extra) = args.first() {
        return Err(format!("unexpected argument '{extra}'"));
    }
    Ok(cmd)
}

fn parse_single_prop_args(
    args: &[String],
    topic: HelpTopic,
    wrap: impl FnOnce(DevicePropCode) -> Command,
) -> Result<Command, String> {
    if args.len() == 1 && args.first().is_some_and(|a| is_help_flag(a)) {
        return Ok(Command::Help(Some(topic)));
    }
    let Some(raw_prop) = args.first() else {
        return Err("missing required <prop> argument".to_owned());
    };
    if let Some(extra) = args.get(1) {
        return Err(format!("unexpected argument '{extra}'"));
    }
    Ok(wrap(parse_prop_code(raw_prop)?))
}

fn parse_set_args(args: &[String]) -> Result<Command, String> {
    if args.len() == 1 && args.first().is_some_and(|a| is_help_flag(a)) {
        return Ok(Command::Help(Some(HelpTopic::Set)));
    }
    let Some(raw_prop) = args.first() else {
        return Err("missing required <prop> and <value> arguments".to_owned());
    };
    let Some(raw_value) = args.get(1) else {
        return Err("missing required <value> argument".to_owned());
    };
    if let Some(extra) = args.get(2) {
        return Err(format!("unexpected argument '{extra}'"));
    }
    Ok(Command::Set {
        prop: parse_prop_code(raw_prop)?,
        value: raw_value.clone(),
    })
}

fn parse_focus_step(raw: &str) -> Result<u16, String> {
    let step = raw
        .parse::<u16>()
        .map_err(|_| format!("invalid focus step '{raw}' (expected 1..={MAX_LENS_DRIVE_STEP})"))?;
    if !(1..=MAX_LENS_DRIVE_STEP).contains(&step) {
        return Err(format!(
            "focus step must be in 1..={MAX_LENS_DRIVE_STEP}, got {step}"
        ));
    }
    Ok(step)
}

fn parse_focus_args(args: &[String]) -> Result<Command, String> {
    if args.first().is_some_and(|a| is_help_flag(a)) {
        return Ok(Command::Help(Some(HelpTopic::Focus)));
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(
            "missing focus action (expected: auto, cancel, near <step>, far <step>, or area <x> <y>)"
                .to_owned(),
        );
    };
    let tail = args.get(1..).unwrap_or(&[]);
    let action = match sub {
        "auto" => {
            if let Some(extra) = tail.first() {
                return Err(format!("unexpected argument '{extra}' after 'focus auto'"));
            }
            FocusAction::Auto
        }
        "cancel" => {
            if let Some(extra) = tail.first() {
                return Err(format!(
                    "unexpected argument '{extra}' after 'focus cancel'"
                ));
            }
            FocusAction::Cancel
        }
        "near" => {
            let [raw_step] = tail else {
                return Err("usage: camdriver focus near <step>".to_owned());
            };
            FocusAction::Near {
                step: parse_focus_step(raw_step)?,
            }
        }
        "far" => {
            let [raw_step] = tail else {
                return Err("usage: camdriver focus far <step>".to_owned());
            };
            FocusAction::Far {
                step: parse_focus_step(raw_step)?,
            }
        }
        "area" => {
            let [raw_x, raw_y] = tail else {
                return Err("usage: camdriver focus area <x> <y>".to_owned());
            };
            FocusAction::Area {
                x: parse_u32_id(raw_x, "AF x coordinate")?,
                y: parse_u32_id(raw_y, "AF y coordinate")?,
            }
        }
        other => {
            return Err(format!(
                "unknown focus action '{other}' (expected: auto, cancel, near, far, or area)"
            ));
        }
    };
    Ok(Command::Focus(action))
}

fn take_flag_value<'a>(
    flag: &str,
    arg: &'a str,
    iter: &mut std::slice::Iter<'a, String>,
) -> Result<Option<&'a str>, String> {
    if arg == flag {
        let val = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        return Ok(Some(val.as_str()));
    }
    if let Some(rest) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
        if rest.is_empty() {
            return Err(format!("missing value for {flag}"));
        }
        return Ok(Some(rest));
    }
    Ok(None)
}

fn parse_capture_args(args: &[String]) -> Result<Command, String> {
    let mut target: Option<CaptureTarget> = None;
    let mut out: Option<PathBuf> = None;
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Capture)));
        }
        if arg == "--sdram" {
            if target == Some(CaptureTarget::Card) {
                return Err("--sdram and --card are mutually exclusive".to_owned());
            }
            target = Some(CaptureTarget::Sdram);
        } else if arg == "--card" {
            if target == Some(CaptureTarget::Sdram) {
                return Err("--sdram and --card are mutually exclusive".to_owned());
            }
            target = Some(CaptureTarget::Card);
        } else if let Some(val) = take_flag_value("--out", arg, &mut iter)? {
            out = Some(PathBuf::from(val));
        } else {
            return Err(format!("unknown capture option '{arg}'"));
        }
    }

    Ok(Command::Capture(CaptureOptions {
        target: target.unwrap_or_default(),
        out,
    }))
}

fn parse_files_args(args: &[String]) -> Result<Command, String> {
    let mut storage_id: Option<u32> = None;
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Files)));
        }
        if let Some(val) = take_flag_value("--storage", arg, &mut iter)? {
            storage_id = Some(parse_u32_id(val, "storage ID")?);
        } else {
            return Err(format!("unknown files option '{arg}'"));
        }
    }

    Ok(Command::Files(FilesOptions { storage_id }))
}

fn parse_download_args(args: &[String]) -> Result<Command, String> {
    let mut handle: Option<u32> = None;
    let mut out: Option<PathBuf> = None;
    let mut thumb = false;
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Download)));
        }
        if arg == "--thumb" {
            thumb = true;
        } else if let Some(val) = take_flag_value("--out", arg, &mut iter)? {
            out = Some(PathBuf::from(val));
        } else if arg.starts_with('-') {
            return Err(format!("unknown download option '{arg}'"));
        } else if handle.is_none() {
            handle = Some(parse_u32_id(arg, "object handle")?);
        } else {
            return Err(format!("unexpected argument '{arg}'"));
        }
    }

    let handle = handle.ok_or_else(|| "missing required <handle> argument".to_owned())?;
    Ok(Command::Download(DownloadOptions { handle, out, thumb }))
}

fn parse_delete_args(args: &[String]) -> Result<Command, String> {
    if args.len() == 1 && args.first().is_some_and(|a| is_help_flag(a)) {
        return Ok(Command::Help(Some(HelpTopic::Delete)));
    }
    let Some(raw_handle) = args.first() else {
        return Err("missing required <handle> argument".to_owned());
    };
    if let Some(extra) = args.get(1) {
        return Err(format!("unexpected argument '{extra}'"));
    }
    Ok(Command::Delete {
        handle: parse_u32_id(raw_handle, "object handle")?,
    })
}

fn parse_events_args(args: &[String]) -> Result<Command, String> {
    let mut seconds: Option<u64> = None;
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Events)));
        }
        if let Some(val) = take_flag_value("--seconds", arg, &mut iter)? {
            let parsed = val.parse::<u64>().map_err(|_| {
                format!("invalid --seconds value '{val}' (expected positive integer)")
            })?;
            if parsed == 0 {
                return Err("--seconds must be greater than 0".to_owned());
            }
            seconds = Some(parsed);
        } else {
            return Err(format!("unknown events option '{arg}'"));
        }
    }

    Ok(Command::Events(EventsOptions { seconds }))
}

fn parse_webcam_args(args: &[String]) -> Result<Command, String> {
    let mut opts = WebcamOptions::default();
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Webcam)));
        }
        if let Some(raw) = take_flag_value("--fps", arg, &mut iter)? {
            let fps = raw
                .parse::<u32>()
                .map_err(|_| format!("invalid --fps value '{raw}' (expected 1..=60)"))?;
            if !(1..=60).contains(&fps) {
                return Err(format!("--fps must be in 1..=60, got {fps}"));
            }
            opts.fps = fps;
        } else if let Some(raw) = take_flag_value("--size", arg, &mut iter)? {
            opts.size = parse_lv_size(raw)?;
        } else if let Some(raw) = take_flag_value("--frames", arg, &mut iter)? {
            let frames = raw.parse::<u64>().map_err(|_| {
                format!("invalid --frames value '{raw}' (expected positive integer)")
            })?;
            if frames == 0 {
                return Err("--frames must be greater than 0".to_owned());
            }
            opts.max_frames = Some(frames);
        } else if arg == "--continuous-af" || arg == "--af-f" {
            opts.continuous_af = true;
        } else {
            return Err(format!("unknown webcam option '{arg}'"));
        }
    }

    Ok(Command::Webcam(opts))
}

fn parse_daemon_args(args: &[String]) -> Result<Command, String> {
    let mut opts = DaemonOptions::default();
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if is_help_flag(arg) {
            return Ok(Command::Help(Some(HelpTopic::Daemon)));
        }
        if let Some(raw) = take_flag_value("--device", arg, &mut iter)? {
            opts.device = Some(PathBuf::from(raw));
        } else if let Some(raw) = take_flag_value("--v4l2-size", arg, &mut iter)? {
            opts.v4l2_size = V4l2OutputSize::parse_str(raw).ok_or_else(|| {
                format!("invalid --v4l2-size value '{raw}' (expected 720p or native)")
            })?;
        } else if arg == "--no-continuous-af" {
            opts.continuous_af = false;
        } else {
            return Err(format!("unknown daemon option '{arg}'"));
        }
    }

    Ok(Command::Daemon(opts))
}

/// Writes help text for either the full CLI or a specific subcommand to `out`.
pub fn format_usage(topic: Option<HelpTopic>) -> &'static str {
    match topic {
        None => {
            "\
Usage: camdriver [--camera <serial|vid:pid|#index>] <command> [options]

Global options:
  --camera <selector>              Select camera: first, vid:pid, serial:<id>, #index, or index
  -h, --help                       Show help

Commands:
  list                             List detected USB PTP cameras
  info                             Show camera details, capabilities, battery, and storage
  props [--all]                    List supported device properties (--all adds unnamed vendor codes)
  get <prop>                       Inspect a single property and its allowed values
  set <prop> <value>               Validate and write a device property value
  reset <prop>                     Reset a device property to its factory default
  focus <action>                   Drive AF/MF focus or move the Live View AF area
  capture [--sdram|--card] [--out <path>]
                                   Capture a still image (defaults to --sdram)
  files [--storage <id>]           List storage volumes and stored objects
  download <handle> [--out <path>] [--thumb]
                                   Download an object or thumbnail to disk
  delete <handle>                  Delete an object from camera storage
  events [--seconds <N>]           Poll and print live camera events
  webcam [--fps <1..=60>] [--size <xga|vga|qvga>] [--frames <N>] [--continuous-af]
                                   Stream Live View to a PipeWire virtual webcam (default: xga)
  daemon [--device <path>] [--v4l2-size <720p|native>] [--no-continuous-af]
                                   Run on-demand V4L2 loopback webcam daemon (/dev/video0)
  install-desktop                  Install camdriver-gui desktop entry and icon for the current user
  install-service                  Install binaries and systemd user unit for camdriver daemon

Property names accept aliases (iso, shutter, aperture, wb, exp-comp, lv-size, ...)
or hexadecimal codes (e.g. 0x500F). Handles and storage IDs accept decimal or 0x... hex."
        }
        Some(HelpTopic::List) => "Usage: camdriver [--camera <sel>] list",
        Some(HelpTopic::Info) => "Usage: camdriver [--camera <sel>] info",
        Some(HelpTopic::Props) => "Usage: camdriver [--camera <sel>] props [--all]",
        Some(HelpTopic::Get) => {
            "Usage: camdriver [--camera <sel>] get <prop>\nExample: camdriver get iso"
        }
        Some(HelpTopic::Set) => {
            "Usage: camdriver [--camera <sel>] set <prop> <value>\nExample: camdriver set exp-comp -333"
        }
        Some(HelpTopic::Reset) => {
            "Usage: camdriver [--camera <sel>] reset <prop>\nExample: camdriver reset wb"
        }
        Some(HelpTopic::Focus) => {
            "Usage: camdriver [--camera <sel>] focus <auto | cancel | near <step> | far <step> | area <x> <y>>"
        }
        Some(HelpTopic::Capture) => {
            "Usage: camdriver [--camera <sel>] capture [--sdram | --card] [--out <path>]"
        }
        Some(HelpTopic::Files) => "Usage: camdriver [--camera <sel>] files [--storage <id>]",
        Some(HelpTopic::Download) => {
            "Usage: camdriver [--camera <sel>] download <handle> [--out <path>] [--thumb]"
        }
        Some(HelpTopic::Delete) => "Usage: camdriver [--camera <sel>] delete <handle>",
        Some(HelpTopic::Events) => "Usage: camdriver [--camera <sel>] events [--seconds <N>]",
        Some(HelpTopic::Webcam) => {
            "Usage: camdriver [--camera <sel>] webcam [--fps <1..=60>] [--size <xga|vga|qvga>] [--frames <N>] [--continuous-af]"
        }
        Some(HelpTopic::Daemon) => {
            "Usage: camdriver [--camera <sel>] daemon [--device <path>] [--v4l2-size <720p|native>] [--no-continuous-af]"
        }
        Some(HelpTopic::InstallDesktop) => "Usage: camdriver install-desktop",
        Some(HelpTopic::InstallService) => "Usage: camdriver install-service",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use ptp_core::nikon;

    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn parses_global_camera_selectors() {
        assert_eq!(parse_args(&[]).unwrap().selector, CameraSelector::First);
        assert_eq!(parse_args(&[]).unwrap().command, Command::Info);

        let cli = parse_args(&s(&["--camera", "04b0:0441", "list"])).unwrap();
        assert_eq!(
            cli.selector,
            CameraSelector::VidPid {
                vendor_id: 0x04B0,
                product_id: 0x0441,
            }
        );
        assert_eq!(cli.command, Command::List);

        let cli = parse_args(&s(&["--camera=serial:1234567", "props"])).unwrap();
        assert_eq!(
            cli.selector,
            CameraSelector::Serial("1234567".to_owned())
        );
        assert_eq!(cli.command, Command::Props { all: false });

        let cli = parse_args(&s(&["--camera", "#2", "info"])).unwrap();
        assert_eq!(cli.selector, CameraSelector::Index(2));
        assert_eq!(cli.command, Command::Info);

        let cli = parse_args(&s(&["--camera", "1"])).unwrap();
        assert_eq!(cli.selector, CameraSelector::Index(1));
        assert_eq!(cli.command, Command::Info);

        assert!(parse_args(&s(&["--camera"])).is_err());
        assert!(parse_args(&s(&["--camera", "#"])).is_err());
        assert!(parse_args(&s(&["--camera", "#abc", "list"])).is_err());
    }

    #[test]
    fn parses_help_and_unknown_commands() {
        assert_eq!(
            parse_args(&s(&["--help"])).unwrap().command,
            Command::Help(None)
        );
        assert_eq!(
            parse_args(&s(&["help", "webcam"])).unwrap().command,
            Command::Help(Some(HelpTopic::Webcam))
        );
        assert_eq!(
            parse_args(&s(&["capture", "-h"])).unwrap().command,
            Command::Help(Some(HelpTopic::Capture))
        );
        assert!(parse_args(&s(&["bogus"])).is_err());
        assert!(parse_args(&s(&["list", "extra"])).is_err());
        assert!(parse_args(&s(&["help", "nope"])).is_err());
    }

    #[test]
    fn parses_property_commands() {
        assert_eq!(
            parse_args(&s(&["get", "iso"])).unwrap().command,
            Command::Get {
                prop: DevicePropCode::EXPOSURE_INDEX,
            }
        );
        assert_eq!(
            parse_args(&s(&["get", "0xD1AC"])).unwrap().command,
            Command::Get {
                prop: nikon::LIVE_VIEW_IMAGE_SIZE,
            }
        );
        assert_eq!(
            parse_args(&s(&["set", "exp-comp", "-333"]))
                .unwrap()
                .command,
            Command::Set {
                prop: DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
                value: "-333".to_owned(),
            }
        );
        assert_eq!(
            parse_args(&s(&["reset", "wb"])).unwrap().command,
            Command::Reset {
                prop: DevicePropCode::WHITE_BALANCE,
            }
        );

        assert!(parse_args(&s(&["get"])).is_err());
        assert!(parse_args(&s(&["get", "unknown-prop"])).is_err());
        assert!(parse_args(&s(&["set", "iso"])).is_err());
        assert!(parse_args(&s(&["set", "iso", "800", "extra"])).is_err());
        assert!(parse_args(&s(&["reset"])).is_err());
    }

    #[test]
    fn parses_focus_commands() {
        assert_eq!(
            parse_args(&s(&["focus", "auto"])).unwrap().command,
            Command::Focus(FocusAction::Auto)
        );
        assert_eq!(
            parse_args(&s(&["focus", "cancel"])).unwrap().command,
            Command::Focus(FocusAction::Cancel)
        );
        assert_eq!(
            parse_args(&s(&["focus", "near", "500"])).unwrap().command,
            Command::Focus(FocusAction::Near { step: 500 })
        );
        assert_eq!(
            parse_args(&s(&["focus", "far", "32767"])).unwrap().command,
            Command::Focus(FocusAction::Far { step: 32_767 })
        );
        assert_eq!(
            parse_args(&s(&["focus", "area", "4128", "2752"]))
                .unwrap()
                .command,
            Command::Focus(FocusAction::Area { x: 4128, y: 2752 })
        );

        assert!(parse_args(&s(&["focus"])).is_err());
        assert!(parse_args(&s(&["focus", "near", "0"])).is_err());
        assert!(parse_args(&s(&["focus", "far", "32768"])).is_err());
        assert!(parse_args(&s(&["focus", "area", "10"])).is_err());
        assert!(parse_args(&s(&["focus", "warp"])).is_err());
    }

    #[test]
    fn parses_capture_and_storage_commands() {
        assert_eq!(
            parse_args(&s(&["capture"])).unwrap().command,
            Command::Capture(CaptureOptions {
                target: CaptureTarget::Sdram,
                out: None,
            })
        );
        assert_eq!(
            parse_args(&s(&["capture", "--card", "--out", "shots/"]))
                .unwrap()
                .command,
            Command::Capture(CaptureOptions {
                target: CaptureTarget::Card,
                out: Some(PathBuf::from("shots/")),
            })
        );
        assert!(parse_args(&s(&["capture", "--sdram", "--card"])).is_err());
        assert!(parse_args(&s(&["capture", "--out"])).is_err());

        assert_eq!(
            parse_args(&s(&["files"])).unwrap().command,
            Command::Files(FilesOptions { storage_id: None })
        );
        assert_eq!(
            parse_args(&s(&["files", "--storage", "0x00010001"]))
                .unwrap()
                .command,
            Command::Files(FilesOptions {
                storage_id: Some(0x0001_0001),
            })
        );
        assert_eq!(
            parse_args(&s(&["download", "0x10002", "--thumb", "--out", "t.jpg"]))
                .unwrap()
                .command,
            Command::Download(DownloadOptions {
                handle: 0x10002,
                out: Some(PathBuf::from("t.jpg")),
                thumb: true,
            })
        );
        assert_eq!(
            parse_args(&s(&["download", "--thumb", "42"]))
                .unwrap()
                .command,
            Command::Download(DownloadOptions {
                handle: 42,
                out: None,
                thumb: true,
            })
        );
        assert_eq!(
            parse_args(&s(&["delete", "0x20001"])).unwrap().command,
            Command::Delete { handle: 0x20001 }
        );

        assert!(parse_args(&s(&["download"])).is_err());
        assert!(parse_args(&s(&["download", "notahandle"])).is_err());
        assert!(parse_args(&s(&["delete"])).is_err());
        assert!(parse_args(&s(&["files", "--storage", "zzz"])).is_err());
    }

    #[test]
    fn parses_events_and_webcam_commands() {
        assert_eq!(
            parse_args(&s(&["events"])).unwrap().command,
            Command::Events(EventsOptions { seconds: None })
        );
        assert_eq!(
            parse_args(&s(&["events", "--seconds", "15"]))
                .unwrap()
                .command,
            Command::Events(EventsOptions { seconds: Some(15) })
        );
        assert!(parse_args(&s(&["events", "--seconds", "0"])).is_err());

        assert_eq!(
            parse_args(&s(&["webcam"])).unwrap().command,
            Command::Webcam(WebcamOptions {
                fps: 30,
                size: LiveViewSize::Xga,
                max_frames: None,
                continuous_af: false,
            })
        );
        assert_eq!(
            parse_args(&s(&[
                "webcam",
                "--fps",
                "60",
                "--size",
                "vga",
                "--frames",
                "90",
                "--continuous-af",
            ]))
            .unwrap()
            .command,
            Command::Webcam(WebcamOptions {
                fps: 60,
                size: LiveViewSize::Vga,
                max_frames: Some(90),
                continuous_af: true,
            })
        );
        assert_eq!(
            parse_args(&s(&["webcam", "--size=QVGA", "--af-f"]))
                .unwrap()
                .command,
            Command::Webcam(WebcamOptions {
                fps: 30,
                size: LiveViewSize::Qvga,
                max_frames: None,
                continuous_af: true,
            })
        );

        assert!(parse_args(&s(&["webcam", "--fps"])).is_err());
        assert!(parse_args(&s(&["webcam", "--fps", "0"])).is_err());
        assert!(parse_args(&s(&["webcam", "--fps", "61"])).is_err());
        assert!(parse_args(&s(&["webcam", "--size", "4k"])).is_err());
        assert!(parse_args(&s(&["webcam", "--frames", "0"])).is_err());
        assert!(parse_args(&s(&["webcam", "--unknown"])).is_err());
    }

    #[test]
    fn parses_props_all_and_install_desktop() {
        assert_eq!(
            parse_args(&s(&["props", "--all"])).unwrap().command,
            Command::Props { all: true }
        );
        assert_eq!(
            parse_args(&s(&["props", "-h"])).unwrap().command,
            Command::Help(Some(HelpTopic::Props))
        );
        assert!(parse_args(&s(&["props", "--bogus"])).is_err());

        assert_eq!(
            parse_args(&s(&["install-desktop"])).unwrap().command,
            Command::InstallDesktop
        );
        assert_eq!(
            parse_args(&s(&["install-desktop", "--help"]))
                .unwrap()
                .command,
            Command::Help(Some(HelpTopic::InstallDesktop))
        );
        assert_eq!(
            parse_args(&s(&["help", "install-desktop"]))
                .unwrap()
                .command,
            Command::Help(Some(HelpTopic::InstallDesktop))
        );
        assert!(parse_args(&s(&["install-desktop", "extra"])).is_err());
    }

    #[test]
    fn parses_daemon_and_install_service_commands() {
        assert_eq!(
            parse_args(&s(&["daemon"])).unwrap().command,
            Command::Daemon(DaemonOptions {
                device: None,
                v4l2_size: V4l2OutputSize::Hd720p,
                continuous_af: true,
            })
        );
        assert_eq!(
            parse_args(&s(&[
                "daemon",
                "--device",
                "/dev/video2",
                "--v4l2-size",
                "native",
                "--no-continuous-af",
            ]))
            .unwrap()
            .command,
            Command::Daemon(DaemonOptions {
                device: Some(PathBuf::from("/dev/video2")),
                v4l2_size: V4l2OutputSize::NativeXga,
                continuous_af: false,
            })
        );
        assert_eq!(
            parse_args(&s(&["daemon", "--v4l2-size=720p"]))
                .unwrap()
                .command,
            Command::Daemon(DaemonOptions::default())
        );
        assert_eq!(
            parse_args(&s(&["daemon", "--help"])).unwrap().command,
            Command::Help(Some(HelpTopic::Daemon))
        );
        assert!(parse_args(&s(&["daemon", "--v4l2-size", "4k"])).is_err());
        assert!(parse_args(&s(&["daemon", "--unknown"])).is_err());

        assert_eq!(
            parse_args(&s(&["install-service"])).unwrap().command,
            Command::InstallService
        );
        assert_eq!(
            parse_args(&s(&["help", "install-service"]))
                .unwrap()
                .command,
            Command::Help(Some(HelpTopic::InstallService))
        );
        assert!(parse_args(&s(&["install-service", "extra"])).is_err());
    }
}
