use std::env;
use std::process::ExitCode;

use camdriver_usb::{UsbPtpSession, list_cameras};
use ptp_core::{OperationCode, nikon};

fn main() -> ExitCode {
    let subcommand = env::args().nth(1);
    let result = match subcommand.as_deref() {
        Some("list") => cmd_list(),
        Some("info") | None => cmd_info(),
        Some(other) => {
            eprintln!("Unknown command: {other}");
            eprintln!("Usage: camdriver [list|info]");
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
    println!("Nikon LiveView: {}", if has_nikon_lv { "supported" } else { "not reported" });

    println!("\nRecognized operations:");
    for &raw in &info.operations_supported {
        let code = OperationCode(raw);
        if let Some(name) = code.standard_name().or_else(|| nikon::operation_name(code)) {
            println!("  0x{raw:04X}  {name}");
        }
    }

    Ok(())
}
