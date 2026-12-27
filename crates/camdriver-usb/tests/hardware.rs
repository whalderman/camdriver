//! Hardware-in-the-loop tests for a physically connected Nikon PTP camera.
//!
//! All tests are `#[ignore]` by default so `cargo test --workspace` remains
//! deterministic without hardware. Run manually when a camera is connected:
//!
//! ```sh
//! cargo test -p camdriver-usb --test hardware -- --ignored --nocapture --test-threads=1
//! ```

#![allow(clippy::unwrap_used)]

use std::thread;
use std::time::{Duration, Instant};

use camdriver_usb::{CameraSelector, NikonLiveView, UsbPtpSession};

#[test]
#[ignore = "requires a connected Nikon USB PTP camera"]
fn hardware_device_info_and_storage() {
    let mut session = UsbPtpSession::open(&CameraSelector::First).unwrap();
    let info = session.device_info().unwrap();
    assert_ne!(info.model, "");
    let storages = session.storage_ids().unwrap();
    eprintln!(
        "Connected: {} {} ({} storage volume(s))",
        info.manufacturer,
        info.model,
        storages.len()
    );
}

#[test]
#[ignore = "requires a connected Nikon USB PTP camera"]
fn hardware_live_view_streams_valid_jpeg() {
    let session = UsbPtpSession::open(&CameraSelector::First).unwrap();
    let mut lv = NikonLiveView::start(session).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_jpeg = false;
    while Instant::now() < deadline {
        if let Some(frame) = lv.poll_frame().unwrap() {
            assert!(frame.jpeg.starts_with(&[0xFF, 0xD8]));
            assert!(frame.jpeg.len() > 1024);
            got_jpeg = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    lv.stop().unwrap();
    assert!(got_jpeg, "timed out waiting for a Live View JPEG frame");
}

#[test]
#[ignore = "requires a connected Nikon USB PTP camera"]
fn hardware_capture_to_sdram_returns_image() {
    let mut session = UsbPtpSession::open(&CameraSelector::First).unwrap();
    let (info, data) = session.capture_to_sdram().unwrap();
    assert!(!data.is_empty(), "capture_to_sdram returned empty image payload");
    eprintln!(
        "Captured to SDRAM: {} ({} bytes, {}x{})",
        info.filename,
        data.len(),
        info.image_pix_width,
        info.image_pix_height
    );
}

#[test]
#[ignore = "requires a connected Nikon USB PTP camera"]
fn hardware_capture_to_card_during_live_view() {
    let session = UsbPtpSession::open(&CameraSelector::First).unwrap();
    let mut lv = NikonLiveView::start(session).unwrap();
    let handles = lv.session_mut().capture_to_card().unwrap();
    assert!(
        !handles.is_empty(),
        "expected at least one ObjectAdded handle from capture_to_card"
    );
    eprintln!("Captured to card during LV: handles={handles:#x?}");
    // Clean up the test image(s) so the card is not cluttered.
    for handle in handles {
        let _ = lv.session_mut().delete_object(handle);
    }
    lv.stop().unwrap();
}
