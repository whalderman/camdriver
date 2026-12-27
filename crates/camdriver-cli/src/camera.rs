//! Camera discovery, device info, and live event polling commands.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use camdriver_usb::{CameraSelector, UsbError, UsbPtpSession, list_cameras};
use ptp_core::{
    DevicePropCode, EventRecord, OperationCode, PtpError, ResponseCode, format_prop_value, nikon,
};

use crate::args::EventsOptions;
use crate::format::{
    format_bytes, format_event_record, format_storage_access, format_storage_type,
};

const EVENT_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const EVENT_IDLE_SLEEP: Duration = Duration::from_millis(50);

/// Lists all detected USB PTP cameras.
pub fn cmd_list() -> Result<(), Box<dyn std::error::Error>> {
    let cameras = list_cameras()?;
    if cameras.is_empty() {
        println!("No USB PTP cameras detected.");
        return Ok(());
    }

    for (idx, cam) in cameras.iter().enumerate() {
        println!(
            "#{idx}  {:04x}:{:04x}  {} {} (serial: {}, interface: {})",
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

/// Shows device details, capabilities, battery level, storage summary, and operations.
pub fn cmd_info(selector: &CameraSelector) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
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

    if info
        .device_properties_supported
        .contains(&DevicePropCode::BATTERY_LEVEL.0)
    {
        match session.get_prop_desc(DevicePropCode::BATTERY_LEVEL) {
            Ok(desc) => println!(
                "Battery      : {}",
                format_prop_value(DevicePropCode::BATTERY_LEVEL, &desc.current_value)
            ),
            Err(err) => println!("Battery      : <unavailable: {err}>"),
        }
    }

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

    if info
        .operations_supported
        .contains(&OperationCode::GET_STORAGE_IDS.0)
    {
        print_storage_summary(&mut session);
    }

    println!("\nRecognized operations:");
    for &raw in &info.operations_supported {
        let code = OperationCode(raw);
        if let Some(name) = code.standard_name().or_else(|| nikon::operation_name(code)) {
            println!("  0x{raw:04X}  {name}");
        }
    }

    Ok(())
}

fn print_storage_summary(session: &mut UsbPtpSession) {
    let ids = match session.storage_ids() {
        Ok(ids) => ids,
        Err(err) => {
            println!("\nStorage      : <unavailable: {err}>");
            return;
        }
    };

    println!("\nStorage:");
    if ids.is_empty() {
        println!("  (no storage volumes reported)");
        return;
    }

    for &sid in &ids {
        match session.storage_info(sid) {
            Ok(st) => {
                let desc = if st.storage_description.is_empty() {
                    "-"
                } else {
                    st.storage_description.as_str()
                };
                let label = if st.volume_label.is_empty() {
                    "-"
                } else {
                    st.volume_label.as_str()
                };
                println!(
                    "  0x{sid:08X}  {desc} (label: {label}, {}, {}, {} / {} free, {} images left)",
                    format_storage_type(st.storage_type),
                    format_storage_access(st.access_capability),
                    format_bytes(st.free_space_in_bytes),
                    format_bytes(st.max_capacity),
                    st.free_space_in_images
                );
            }
            Err(err) => println!("  0x{sid:08X}  <unavailable: {err}>"),
        }
    }
}

/// Polls USB interrupt events and `Nikon::GetEvent` (`0x90C7`) until `--seconds` or Ctrl-C.
pub fn cmd_events(
    selector: &CameraSelector,
    opts: EventsOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let info = session.device_info()?;
    let supports_nikon_events = info.operations_supported.contains(&nikon::GET_EVENT.0);

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop_flag = Arc::clone(&stop);
        let _ = ctrlc::set_handler(move || {
            stop_flag.store(true, Ordering::Release);
        });
    }

    let deadline = opts.seconds.map(|s| Instant::now() + Duration::from_secs(s));
    if let Some(secs) = opts.seconds {
        println!("Polling camera events for {secs}s (Nikon GetEvent: {supports_nikon_events})...");
    } else {
        println!(
            "Polling camera events until Ctrl-C (Nikon GetEvent: {supports_nikon_events})..."
        );
    }

    let start = Instant::now();
    let mut total_events = 0u64;

    while !stop.load(Ordering::Acquire) {
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }

        if supports_nikon_events {
            match session.poll_nikon_events() {
                Ok(events) => {
                    for event in events {
                        print_event("nikon", start.elapsed(), &event);
                        total_events += 1;
                    }
                }
                Err(UsbError::Ptp(PtpError::DeviceResponse(
                    ResponseCode::DEVICE_BUSY | ResponseCode::OPERATION_NOT_SUPPORTED,
                ))) => {}
                Err(err) => return Err(err.into()),
            }
        }

        let wait = deadline
            .map_or(EVENT_POLL_TIMEOUT, |dl| {
                dl.saturating_duration_since(Instant::now())
                    .min(EVENT_POLL_TIMEOUT)
            });
        if wait.is_zero() {
            break;
        }

        let poll_start = Instant::now();
        if let Some(container) = session.poll_interrupt_event(wait)? {
            let record = EventRecord::from(container);
            print_event("usb  ", start.elapsed(), &record);
            total_events += 1;
        } else {
            let elapsed = poll_start.elapsed();
            if elapsed < EVENT_IDLE_SLEEP {
                let remaining = deadline
                    .map_or(EVENT_IDLE_SLEEP, |dl| {
                        dl.saturating_duration_since(Instant::now())
                    })
                    .min(EVENT_IDLE_SLEEP.saturating_sub(elapsed));
                if !remaining.is_zero() {
                    thread::sleep(remaining);
                }
            }
        }
    }

    println!("Stopped ({total_events} events received).");
    Ok(())
}

fn print_event(source: &str, elapsed: Duration, event: &EventRecord) {
    println!(
        "[{:7.3}s] {source}  {}",
        elapsed.as_secs_f64(),
        format_event_record(event)
    );
}
