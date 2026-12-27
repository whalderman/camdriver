//! Nikon vendor-specific PTP extension codes (0x9000–0x9FFF, 0xA000–0xAFFF)
//! and Live View payload parsing.

use crate::codes::{OperationCode, ResponseCode};
use crate::error::PtpError;

/// USB Vendor ID for Nikon Corporation.
pub const VENDOR_ID: u16 = 0x04B0;

pub const INITIATE_CAPTURE_REC_IN_SDRAM: OperationCode = OperationCode(0x90C0);
pub const GET_EVENT: OperationCode = OperationCode(0x90C7);
pub const DEVICE_READY: OperationCode = OperationCode(0x90C8);
pub const START_LIVE_VIEW: OperationCode = OperationCode(0x9201);
pub const END_LIVE_VIEW: OperationCode = OperationCode(0x9202);
pub const GET_LIVE_VIEW_IMAGE: OperationCode = OperationCode(0x9203);
pub const DRIVE_LENS: OperationCode = OperationCode(0x9204);

pub const HARDWARE_ERROR: ResponseCode = ResponseCode(0xA001);
pub const OUT_OF_FOCUS: ResponseCode = ResponseCode(0xA002);
pub const CHANGE_CAMERA_MODE_FAILED: ResponseCode = ResponseCode(0xA003);
pub const INVALID_STATUS: ResponseCode = ResponseCode(0xA004);
pub const SET_PROPERTY_NOT_SUPPORTED: ResponseCode = ResponseCode(0xA005);
pub const WB_RESET_ERROR: ResponseCode = ResponseCode(0xA006);
pub const SHUTTER_SPEED_BULB: ResponseCode = ResponseCode(0xA008);
pub const NOT_LIVE_VIEW: ResponseCode = ResponseCode(0xA00B);

/// Live View header size on Nikon D850 and other MAID3 Type 9–22 bodies
/// (8-byte info prefix + 376-byte big-endian display/AF telemetry header).
pub const D850_LIVE_VIEW_HEADER_LEN: usize = 384;

/// Zero-copy split of a Nikon `GetLiveViewImage` (`0x9203`) Data payload into
/// its vendor metadata header and embedded JPEG bitstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveViewFrame<'a> {
    pub header: &'a [u8],
    pub jpeg: &'a [u8],
}

/// Returns a human-readable name for known Nikon vendor extension opcodes.
#[must_use]
pub const fn operation_name(code: OperationCode) -> Option<&'static str> {
    match code.0 {
        0x90C0 => Some("Nikon::InitiateCaptureRecInSdram"),
        0x90C7 => Some("Nikon::GetEvent"),
        0x90C8 => Some("Nikon::DeviceReady"),
        0x9201 => Some("Nikon::StartLiveView"),
        0x9202 => Some("Nikon::EndLiveView"),
        0x9203 => Some("Nikon::GetLiveViewImage"),
        0x9204 => Some("Nikon::DriveLens"),
        _ => None,
    }
}

/// Returns a human-readable name for known Nikon vendor response codes.
#[must_use]
pub const fn response_name(code: ResponseCode) -> Option<&'static str> {
    match code.0 {
        0xA001 => Some("Nikon::HardwareError"),
        0xA002 => Some("Nikon::OutOfFocus"),
        0xA003 => Some("Nikon::ChangeCameraModeFailed"),
        0xA004 => Some("Nikon::InvalidStatus"),
        0xA005 => Some("Nikon::SetPropertyNotSupported"),
        0xA006 => Some("Nikon::WbResetError"),
        0xA008 => Some("Nikon::ShutterSpeedBulb"),
        0xA00B => Some("Nikon::NotLiveView"),
        _ => None,
    }
}

const KNOWN_LIVE_VIEW_HEADER_LENS: [usize; 4] = [D850_LIVE_VIEW_HEADER_LEN, 128, 64, 0];
const MAX_LIVE_VIEW_HEADER_SCAN: usize = 1024;
const MIN_JPEG_FRAME_LEN: usize = 4;

fn starts_with_jpeg_soi(slice: &[u8]) -> bool {
    slice.len() >= MIN_JPEG_FRAME_LEN && matches!(slice.get(..3), Some([0xFF, 0xD8, 0xFF]))
}

/// Splits a raw Nikon `GetLiveViewImage` (`0x9203`) payload into its vendor
/// header and embedded JPEG frame.
pub fn parse_live_view_frame(payload: &[u8]) -> Result<LiveViewFrame<'_>, PtpError> {
    for offset in KNOWN_LIVE_VIEW_HEADER_LENS {
        if let Some(tail) = payload.get(offset..)
            && starts_with_jpeg_soi(tail)
            && let Some((header, jpeg)) = payload.split_at_checked(offset)
        {
            return Ok(LiveViewFrame { header, jpeg });
        }
    }

    let scan_end = payload.len().min(MAX_LIVE_VIEW_HEADER_SCAN);
    for offset in 0..scan_end {
        if let Some(tail) = payload.get(offset..)
            && starts_with_jpeg_soi(tail)
            && let Some((header, jpeg)) = payload.split_at_checked(offset)
        {
            return Ok(LiveViewFrame { header, jpeg });
        }
    }

    Err(PtpError::InvalidLiveViewFrame)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const MINIMAL_JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x04, 0xFF, 0xD9];

    #[test]
    fn parses_d850_384_byte_header_and_jpeg() {
        let mut payload = vec![0xAAu8; D850_LIVE_VIEW_HEADER_LEN];
        payload.extend_from_slice(MINIMAL_JPEG);

        let frame = parse_live_view_frame(&payload).unwrap();
        assert_eq!(frame.header.len(), D850_LIVE_VIEW_HEADER_LEN);
        assert_eq!(frame.jpeg, MINIMAL_JPEG);
    }

    #[test]
    fn ignores_false_ff_d8_inside_d850_telemetry_header() {
        let mut payload = vec![0u8; D850_LIVE_VIEW_HEADER_LEN];
        // Big-endian integer sequence starting with FF D8 (not followed by FF marker).
        payload[54..58].copy_from_slice(&[0xFF, 0xD8, 0x00, 0x2A]);
        let real_jpeg = &[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9];
        payload.extend_from_slice(real_jpeg);

        let frame = parse_live_view_frame(&payload).unwrap();
        assert_eq!(frame.header.len(), D850_LIVE_VIEW_HEADER_LEN);
        assert_eq!(frame.jpeg, real_jpeg);
    }

    #[test]
    fn parses_legacy_64_and_128_byte_headers_and_fallback_offset() {
        for offset in [0usize, 64, 128, 512] {
            let mut payload = vec![0x11u8; offset];
            payload.extend_from_slice(MINIMAL_JPEG);

            let frame = parse_live_view_frame(&payload).unwrap();
            assert_eq!(frame.header.len(), offset);
            assert_eq!(frame.jpeg, MINIMAL_JPEG);
        }
    }

    #[test]
    fn rejects_missing_or_truncated_jpeg() {
        assert_eq!(
            parse_live_view_frame(&[]).unwrap_err(),
            PtpError::InvalidLiveViewFrame
        );
        assert_eq!(
            parse_live_view_frame(&vec![0u8; D850_LIVE_VIEW_HEADER_LEN]).unwrap_err(),
            PtpError::InvalidLiveViewFrame
        );

        let mut too_short = vec![0u8; D850_LIVE_VIEW_HEADER_LEN];
        too_short.extend_from_slice(&[0xFF, 0xD8, 0xFF]);
        assert_eq!(
            parse_live_view_frame(&too_short).unwrap_err(),
            PtpError::InvalidLiveViewFrame
        );

        let mut past_window = vec![0u8; 1024];
        past_window.extend_from_slice(MINIMAL_JPEG);
        assert_eq!(
            parse_live_view_frame(&past_window).unwrap_err(),
            PtpError::InvalidLiveViewFrame
        );
    }

    #[test]
    fn formats_nikon_vendor_response_codes() {
        assert_eq!(INVALID_STATUS.to_string(), "0xA004 (Nikon::InvalidStatus)");
        assert_eq!(NOT_LIVE_VIEW.to_string(), "0xA00B (Nikon::NotLiveView)");
    }
}
