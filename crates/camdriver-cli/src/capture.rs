//! Focus driving and still capture (SDRAM tether and memory card) commands.

use std::fs;
use std::path::{Path, PathBuf};

use camdriver_usb::{CameraSelector, UsbPtpSession};
use ptp_core::LensDriveDirection;

use crate::args::{CaptureOptions, CaptureTarget, FocusAction};
use crate::format::{format_bytes, sanitize_filename};

/// Executes autofocus, cancellation, manual lens stepping, or Live View AF area moves.
pub fn cmd_focus(
    selector: &CameraSelector,
    action: FocusAction,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    match action {
        FocusAction::Auto => {
            session.autofocus()?;
            println!("Autofocus complete.");
        }
        FocusAction::Cancel => {
            session.cancel_autofocus()?;
            println!("Autofocus cancelled.");
        }
        FocusAction::Near { step } => {
            session.drive_lens(LensDriveDirection::Closer, step)?;
            println!("Drove focus near by {step} steps.");
        }
        FocusAction::Far { step } => {
            session.drive_lens(LensDriveDirection::Farther, step)?;
            println!("Drove focus far by {step} steps.");
        }
        FocusAction::Area { x, y } => {
            session.set_af_area(x, y)?;
            println!("Moved AF area to ({x}, {y}).");
        }
    }
    Ok(())
}

/// Triggers a still capture to SDRAM (default) or memory card.
pub fn cmd_capture(
    selector: &CameraSelector,
    opts: &CaptureOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    match opts.target {
        CaptureTarget::Sdram => capture_sdram(&mut session, opts.out.as_deref()),
        CaptureTarget::Card => capture_card(&mut session, opts.out.as_deref()),
    }
}

fn capture_sdram(
    session: &mut UsbPtpSession,
    out: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (info, data) = session.capture_to_sdram()?;
    let fallback_name = if info.object_format == ptp_core::ObjectFormatCode::EXIF_JPEG {
        "capture.jpg"
    } else {
        "capture.bin"
    };
    let safe_name = sanitize_filename(&info.filename, fallback_name);
    let dest = resolve_output_path(out, &safe_name);

    fs::write(&dest, &data)?;
    println!(
        "Saved {} ({}, {}, {}x{})",
        dest.display(),
        format_bytes(data.len() as u64),
        info.object_format,
        info.image_pix_width,
        info.image_pix_height
    );
    Ok(())
}

fn capture_card(
    session: &mut UsbPtpSession,
    out: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let handles = session.capture_to_card()?;
    if handles.is_empty() {
        println!("Capture completed (no new object handles reported).");
        return Ok(());
    }

    println!("Captured {} object(s) to card:", handles.len());
    let mut buf = Vec::new();
    for (idx, &handle) in handles.iter().enumerate() {
        let info = session.object_info(handle).ok();
        let default_name = format!("object_{handle:08x}.bin");
        let filename = info
            .as_ref()
            .map_or_else(|| default_name.clone(), |i| sanitize_filename(&i.filename, &default_name));

        if let Some(target_path) = out {
            let dest = if target_path.is_dir() || handles.len() > 1 {
                if !target_path.exists() {
                    fs::create_dir_all(target_path)?;
                }
                target_path.join(&filename)
            } else {
                target_path.to_path_buf()
            };
            session.get_object(handle, &mut buf)?;
            fs::write(&dest, &buf)?;
            println!(
                "  #{idx}  0x{handle:08X}  {filename} -> {} ({})",
                dest.display(),
                format_bytes(buf.len() as u64)
            );
        } else if let Some(info) = info {
            println!(
                "  #{idx}  0x{handle:08X}  {filename} ({}, {})",
                format_bytes(u64::from(info.object_compressed_size)),
                info.object_format
            );
        } else {
            println!("  #{idx}  0x{handle:08X}");
        }
    }
    Ok(())
}

fn resolve_output_path(out: Option<&Path>, default_name: &str) -> PathBuf {
    match out {
        Some(path) if path.is_dir() => path.join(default_name),
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(default_name),
    }
}
