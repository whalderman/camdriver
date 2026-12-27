use std::env;
use std::process::ExitCode;

use camdriver_usb::{UsbPtpSession, list_cameras};
use ptp_core::{OperationCode, nikon};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod frame;
#[cfg(target_os = "linux")]
mod pipewire_cam;

/// Parsed options for `camdriver webcam`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebcamArgs {
    fps: u32,
    max_frames: Option<u64>,
    show_help: bool,
}

impl Default for WebcamArgs {
    fn default() -> Self {
        Self {
            fps: 30,
            max_frames: None,
            show_help: false,
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("list") => cmd_list(),
        Some("info") | None => cmd_info(),
        Some("webcam") => cmd_webcam(args.get(1..).unwrap_or(&[])),
        Some("-h" | "--help" | "help") => {
            print_usage();
            Ok(())
        }
        Some(other) => {
            eprintln!("Unknown command: {other}");
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    eprintln!("Usage: camdriver <command> [options]");
    eprintln!("Commands:");
    eprintln!("  list                             List connected USB PTP cameras");
    eprintln!("  info                             Show camera details and supported operations");
    eprintln!("  webcam [--fps <1..=60>] [--frames <N>]");
    eprintln!("                                   Stream Live View to a PipeWire virtual webcam");
}

fn parse_webcam_args(args: &[String]) -> Result<WebcamArgs, String> {
    let mut parsed = WebcamArgs::default();
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                parsed.show_help = true;
                return Ok(parsed);
            }
            "--fps" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for --fps (expected 1..=60)".to_owned())?;
                let fps: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid --fps value '{raw}' (expected 1..=60)"))?;
                if !(1..=60).contains(&fps) {
                    return Err(format!("--fps must be in 1..=60, got {fps}"));
                }
                parsed.fps = fps;
            }
            "--frames" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for --frames (expected positive integer)".to_owned())?;
                let frames: u64 = raw.parse().map_err(|_| {
                    format!("invalid --frames value '{raw}' (expected positive integer)")
                })?;
                if frames == 0 {
                    return Err("--frames must be greater than 0".to_owned());
                }
                parsed.max_frames = Some(frames);
            }
            other => {
                return Err(format!("unknown webcam option: {other}"));
            }
        }
    }

    Ok(parsed)
}

fn cmd_webcam(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let parsed = parse_webcam_args(args)?;
    if parsed.show_help {
        println!("Usage: camdriver webcam [--fps <1..=60>] [--frames <N>]");
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let opts = pipewire_cam::WebcamOptions {
            fps: parsed.fps,
            max_frames: parsed.max_frames,
        };
        pipewire_cam::run_webcam(opts)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = parsed;
        Err("PipeWire virtual webcam output is currently supported only on Linux".into())
    }
}

fn cmd_list() -> Result<(), Box<dyn std::error::Error>> {
    let cameras = list_cameras()?;
    if cameras.is_empty() {
        println!("No USB PTP cameras detected.");
        return Ok(());
    }

    for cam in cameras {
        println!(
            "{:04x}:{:04x}  {} {} (serial: {}, interface: {})",
            cam.vendor_id,
            cam.product_id,
            cam.manufacturer.as_deref().unwrap_or("Unknown"),
            cam.product.as_deref().unwrap_or("PTP Camera"),
            cam.serial_number.as_deref().unwrap_or("-"),
            cam.interface_number,
        );
    }
    Ok(())
}

fn cmd_info() -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open_first()?;
    let info = session.device_info()?;

    println!("Manufacturer : {}", info.manufacturer);
    println!("Model        : {}", info.model);
    println!("Firmware     : {}", info.device_version);
    println!("Serial       : {}", info.serial_number);
    println!(
        "PTP Version  : {}.{:02}",
        info.standard_version / 100,
        info.standard_version % 100
    );
    println!(
        "Vendor Ext   : 0x{:08X} ({})",
        info.vendor_extension_id, info.vendor_extension_desc
    );
    println!(
        "Capabilities : {} operations, {} events, {} properties",
        info.operations_supported.len(),
        info.events_supported.len(),
        info.device_properties_supported.len(),
    );

    let has_nikon_lv = info
        .operations_supported
        .contains(&nikon::START_LIVE_VIEW.0)
        && info
            .operations_supported
            .contains(&nikon::GET_LIVE_VIEW_IMAGE.0);
    println!(
        "Nikon LiveView: {}",
        if has_nikon_lv {
            "supported"
        } else {
            "not reported"
        }
    );

    println!("\nRecognized operations:");
    for &raw in &info.operations_supported {
        let code = OperationCode(raw);
        if let Some(name) = code.standard_name().or_else(|| nikon::operation_name(code)) {
            println!("  0x{raw:04X}  {name}");
        }
    }

    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn parses_default_and_explicit_webcam_args() {
        assert_eq!(
            parse_webcam_args(&[]).unwrap(),
            WebcamArgs {
                fps: 30,
                max_frames: None,
                show_help: false,
            }
        );
        assert_eq!(
            parse_webcam_args(&s(&["--fps", "24", "--frames", "90"])).unwrap(),
            WebcamArgs {
                fps: 24,
                max_frames: Some(90),
                show_help: false,
            }
        );
        assert!(parse_webcam_args(&s(&["--help"])).unwrap().show_help);
    }

    #[test]
    fn rejects_invalid_webcam_args() {
        assert!(parse_webcam_args(&s(&["--fps"])).is_err());
        assert!(parse_webcam_args(&s(&["--fps", "0"])).is_err());
        assert!(parse_webcam_args(&s(&["--fps", "61"])).is_err());
        assert!(parse_webcam_args(&s(&["--frames", "0"])).is_err());
        assert!(parse_webcam_args(&s(&["--unknown"])).is_err());
    }
}
