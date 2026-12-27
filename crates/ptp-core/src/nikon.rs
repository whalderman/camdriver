//! Nikon vendor-specific PTP extension codes (`0x9000`–`0x9FFF`, `0xA000`–`0xAFFF`,
//! `0xC000`–`0xCFFF`, `0xD000`–`0xDFFF`) and Live View payload parsing.

use crate::codes::{DevicePropCode, EventCode, OperationCode, ResponseCode};
use crate::cursor::Cursor;
use crate::error::PtpError;

/// USB Vendor ID for Nikon Corporation.
pub const VENDOR_ID: u16 = 0x04B0;

// --- Operation codes ---
pub const INITIATE_CAPTURE_REC_IN_SDRAM: OperationCode = OperationCode(0x90C0);
pub const AF_DRIVE: OperationCode = OperationCode(0x90C1);
pub const CHANGE_CAMERA_MODE: OperationCode = OperationCode(0x90C2);
pub const DELETE_IMAGES_IN_SDRAM: OperationCode = OperationCode(0x90C3);
pub const GET_LARGE_THUMB: OperationCode = OperationCode(0x90C4);
pub const GET_EVENT: OperationCode = OperationCode(0x90C7);
pub const DEVICE_READY: OperationCode = OperationCode(0x90C8);
pub const GET_VENDOR_PROP_CODES: OperationCode = OperationCode(0x90CA);
pub const AF_AND_CAPTURE_REC_IN_SDRAM: OperationCode = OperationCode(0x90CB);
pub const START_LIVE_VIEW: OperationCode = OperationCode(0x9201);
pub const END_LIVE_VIEW: OperationCode = OperationCode(0x9202);
pub const GET_LIVE_VIEW_IMAGE: OperationCode = OperationCode(0x9203);
pub const DRIVE_LENS: OperationCode = OperationCode(0x9204);
pub const CHANGE_AF_AREA: OperationCode = OperationCode(0x9205);
pub const AF_DRIVE_CANCEL: OperationCode = OperationCode(0x9206);
pub const INITIATE_CAPTURE_REC_IN_MEDIA: OperationCode = OperationCode(0x9207);
pub const START_MOVIE_REC_IN_CARD: OperationCode = OperationCode(0x920A);
pub const END_MOVIE_REC: OperationCode = OperationCode(0x920B);

// --- Response codes ---
pub const HARDWARE_ERROR: ResponseCode = ResponseCode(0xA001);
pub const OUT_OF_FOCUS: ResponseCode = ResponseCode(0xA002);
pub const CHANGE_CAMERA_MODE_FAILED: ResponseCode = ResponseCode(0xA003);
pub const INVALID_STATUS: ResponseCode = ResponseCode(0xA004);
pub const SET_PROPERTY_NOT_SUPPORTED: ResponseCode = ResponseCode(0xA005);
pub const WB_RESET_ERROR: ResponseCode = ResponseCode(0xA006);
pub const SHUTTER_SPEED_BULB: ResponseCode = ResponseCode(0xA008);
pub const NOT_LIVE_VIEW: ResponseCode = ResponseCode(0xA00B);

// --- Event codes ---
pub const OBJECT_ADDED_IN_SDRAM: EventCode = EventCode(0xC101);
pub const CAPTURE_COMPLETE_REC_IN_SDRAM: EventCode = EventCode(0xC102);
pub const PREVIEW_IMAGE_ADDED: EventCode = EventCode(0xC104);

// --- Device property codes ---
/// Live View AF-area mode (`0` = Face-priority, `1` = Wide-area, `2` = Normal-area,
/// `3` = Subject-tracking, `4` = Pinpoint).
pub const LIVE_VIEW_AF_AREA: DevicePropCode = DevicePropCode(0xD05D);
/// Live View AF focus mode (`0` = AF-S, `1`/`2` = AF-F, `3` = MF (Fixed), `4` = MF).
pub const LIVE_VIEW_AF_FOCUS: DevicePropCode = DevicePropCode(0xD061);
/// Bitmask reporting why movie recording to card is currently prohibited
/// (`eNkMAIDMovRecInCardProhibit` on D850 and newer bodies).
pub const MOVIE_REC_PROHIBIT_CONDITION: DevicePropCode = DevicePropCode(0xD0A4);
pub const SHUTTER_SPEED: DevicePropCode = DevicePropCode(0xD100);
pub const RECORDING_MEDIA: DevicePropCode = DevicePropCode(0xD10B);
/// Autofocus mode (`0` = AF-S, `1` = AF-C, `2` = AF-A, `3` = MF (Fixed), `4` = MF).
pub const AUTOFOCUS_MODE: DevicePropCode = DevicePropCode(0xD161);
pub const LIVE_VIEW_STATUS: DevicePropCode = DevicePropCode(0xD1A2);
pub const LIVE_VIEW_IMAGE_ZOOM_RATIO: DevicePropCode = DevicePropCode(0xD1A3);
pub const LIVE_VIEW_PROHIBIT_CONDITION: DevicePropCode = DevicePropCode(0xD1A4);
/// Live View selector (`0` = Still, `1` = Movie).
pub const LIVE_VIEW_SELECTOR: DevicePropCode = DevicePropCode(0xD1A6);
/// Note: `libgphoto2` maps `0xD1A9` to `MovieFNumber` on some bodies while
/// `MovieRecProhibitCondition` uses `0xD0A4` on newer Z-series bodies.
pub const START_MOVIE_REC_PROHIBIT_CONDITION: DevicePropCode = DevicePropCode(0xD1A9);
/// Live View JPEG size (`1` = QVGA, `2` = VGA, `3` = XGA).
pub const LIVE_VIEW_IMAGE_SIZE: DevicePropCode = DevicePropCode(0xD1AC);

/// Direction parameter for `DRIVE_LENS` (`0x9204` / `MfDrive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum LensDriveDirection {
    Closer = 1,
    Farther = 2,
}

/// Live View output resolution preset for `LIVE_VIEW_IMAGE_SIZE` (`0xD1AC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LiveViewSize {
    Qvga = 1,
    Vga = 2,
    Xga = 3,
}

impl LiveViewSize {
    /// Returns the nominal `(width, height)` pixel dimensions for this preset.
    #[must_use]
    pub const fn dimensions(self) -> (u16, u16) {
        match self {
            Self::Qvga => (320, 240),
            Self::Vga => (640, 480),
            Self::Xga => (1024, 768),
        }
    }
}

impl TryFrom<u8> for LiveViewSize {
    type Error = PtpError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Qvga),
            2 => Ok(Self::Vga),
            3 => Ok(Self::Xga),
            other => Err(PtpError::InvalidPropertyValue {
                data_type: 0x0002,
                reason: match other {
                    0 => "live view size 0 is out of range (expected 1..=3)",
                    _ => "unknown live view size (expected 1..=3)",
                },
            }),
        }
    }
}

/// Live View header size on Nikon `D850` and other MAID3 Type 9–22 bodies
/// (8-byte info prefix + 376-byte big-endian display/AF telemetry header).
pub const D850_LIVE_VIEW_HEADER_LEN: usize = 384;

/// Byte offset of the in-focus status byte inside the 384-byte `D850` header
/// (`0` = no info, `1` = not focused, `2` = focused).
const D850_LV_FOCUS_STATE_OFFSET: usize = 48;

/// Decoded telemetry from a Nikon `D850` (Type 9–22) 384-byte big-endian
/// `GetLiveViewImage` (`0x9203`) header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveViewHeaderInfo {
    pub jpeg_width: u16,
    pub jpeg_height: u16,
    pub frame_width: u16,
    pub frame_height: u16,
    pub af_width: u16,
    pub af_height: u16,
    pub af_center_x: u16,
    pub af_center_y: u16,
    pub focus_state: u8,
    pub zoom_active: bool,
}

/// Zero-copy split of a Nikon `GetLiveViewImage` (`0x9203`) Data payload into
/// its vendor metadata header and embedded JPEG bitstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveViewFrame<'a> {
    pub header: &'a [u8],
    pub jpeg: &'a [u8],
}

impl LiveViewFrame<'_> {
    /// Parses big-endian display and AF telemetry from a 384-byte `D850`
    /// (MAID3 Type 9–22) Live View header. Returns `None` if the header is
    /// shorter than [`D850_LIVE_VIEW_HEADER_LEN`].
    #[must_use]
    pub fn parse_d850_header(&self) -> Option<LiveViewHeaderInfo> {
        if self.header.len() < D850_LIVE_VIEW_HEADER_LEN {
            return None;
        }
        let mut cursor = Cursor::new(self.header);

        let jpeg_width = cursor.read_u16_be().ok()?;
        let jpeg_height = cursor.read_u16_be().ok()?;
        let frame_width = cursor.read_u16_be().ok()?;
        let frame_height = cursor.read_u16_be().ok()?;
        let display_width = cursor.read_u16_be().ok()?;
        let display_height = cursor.read_u16_be().ok()?;
        let _display_center_x = cursor.read_u16_be().ok()?;
        let _display_center_y = cursor.read_u16_be().ok()?;
        let af_width = cursor.read_u16_be().ok()?;
        let af_height = cursor.read_u16_be().ok()?;
        let af_center_x = cursor.read_u16_be().ok()?;
        let af_center_y = cursor.read_u16_be().ok()?;

        cursor.seek(D850_LV_FOCUS_STATE_OFFSET).ok()?;
        let focus_state = cursor.read_u8().ok()?;

        let zoom_active = (frame_width > 0 && display_width > 0 && display_width < frame_width)
            || (frame_height > 0 && display_height > 0 && display_height < frame_height);

        Some(LiveViewHeaderInfo {
            jpeg_width,
            jpeg_height,
            frame_width,
            frame_height,
            af_width,
            af_height,
            af_center_x,
            af_center_y,
            focus_state,
            zoom_active,
        })
    }
}

/// Returns a human-readable name for known Nikon vendor extension opcodes.
#[must_use]
pub const fn operation_name(code: OperationCode) -> Option<&'static str> {
    match code.0 {
        0x90C0 => Some("Nikon::InitiateCaptureRecInSdram"),
        0x90C1 => Some("Nikon::AfDrive"),
        0x90C2 => Some("Nikon::ChangeCameraMode"),
        0x90C3 => Some("Nikon::DeleteImagesInSdram"),
        0x90C4 => Some("Nikon::GetLargeThumb"),
        0x90C7 => Some("Nikon::GetEvent"),
        0x90C8 => Some("Nikon::DeviceReady"),
        0x90CA => Some("Nikon::GetVendorPropCodes"),
        0x90CB => Some("Nikon::AfAndCaptureRecInSdram"),
        0x9201 => Some("Nikon::StartLiveView"),
        0x9202 => Some("Nikon::EndLiveView"),
        0x9203 => Some("Nikon::GetLiveViewImage"),
        0x9204 => Some("Nikon::DriveLens"),
        0x9205 => Some("Nikon::ChangeAfArea"),
        0x9206 => Some("Nikon::AfDriveCancel"),
        0x9207 => Some("Nikon::InitiateCaptureRecInMedia"),
        0x920A => Some("Nikon::StartMovieRecInCard"),
        0x920B => Some("Nikon::EndMovieRec"),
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

/// Returns a human-readable name for known Nikon vendor event codes.
#[must_use]
pub const fn event_name(code: EventCode) -> Option<&'static str> {
    match code.0 {
        0xC101 => Some("Nikon::ObjectAddedInSDRAM"),
        0xC102 => Some("Nikon::CaptureCompleteRecInSdram"),
        0xC104 => Some("Nikon::PreviewImageAdded"),
        _ => None,
    }
}

/// Returns a human-readable name for known Nikon vendor device property codes.
#[must_use]
pub const fn prop_name(code: DevicePropCode) -> Option<&'static str> {
    match code.0 {
        0xD05D => Some("Nikon::LiveViewAfArea"),
        0xD061 => Some("Nikon::LiveViewAfFocus"),
        0xD0A4 => Some("Nikon::MovieRecProhibitCondition"),
        0xD100 => Some("Nikon::ShutterSpeed"),
        0xD10B => Some("Nikon::RecordingMedia"),
        0xD161 => Some("Nikon::AutofocusMode"),
        0xD1A2 => Some("Nikon::LiveViewStatus"),
        0xD1A3 => Some("Nikon::LiveViewImageZoomRatio"),
        0xD1A4 => Some("Nikon::LiveViewProhibitCondition"),
        0xD1A6 => Some("Nikon::LiveViewSelector"),
        0xD1A9 => Some("Nikon::StartMovieRecProhibitCondition"),
        0xD1AC => Some("Nikon::LiveViewImageSize"),
        _ => None,
    }
}

/// Translates known `eNkMAIDMovRecInCardProhibit` (`0xD0A4`) bitmask flags into
/// a plain-language reason why movie recording to card is currently blocked.
#[must_use]
pub const fn describe_movie_rec_prohibit_condition(mask: u32) -> Option<&'static str> {
    if mask & 0x0000_0001 != 0 {
        Some("no memory card is inserted")
    } else if mask & 0x0000_0002 != 0 {
        Some("memory card error — check or replace the card")
    } else if mask & 0x0000_0004 != 0 {
        Some("memory card is not formatted")
    } else if mask & 0x0000_0008 != 0 {
        Some("memory card is full")
    } else if mask & 0x0000_0800 != 0 {
        Some("memory card is write-protected — unlock the card switch")
    } else if mask & 0x0000_0400 != 0 {
        Some("movie recording is already in progress")
    } else if mask & 0x0000_1000 != 0 {
        Some("Live View is zoomed in — zoom back out to 1×")
    } else if mask & 0x0000_0380 != 0 {
        Some("camera is still writing to the memory card — wait a moment")
    } else {
        None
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
    fn parses_d850_header_telemetry_fields() {
        let mut payload = vec![0u8; D850_LIVE_VIEW_HEADER_LEN];
        payload[0..2].copy_from_slice(&640u16.to_be_bytes()); // jpeg_width
        payload[2..4].copy_from_slice(&426u16.to_be_bytes()); // jpeg_height
        payload[4..6].copy_from_slice(&8256u16.to_be_bytes()); // frame_width
        payload[6..8].copy_from_slice(&5504u16.to_be_bytes()); // frame_height
        payload[8..10].copy_from_slice(&4128u16.to_be_bytes()); // display_width (zoomed)
        payload[10..12].copy_from_slice(&2752u16.to_be_bytes()); // display_height
        payload[12..14].copy_from_slice(&4128u16.to_be_bytes()); // display_center_x
        payload[14..16].copy_from_slice(&2752u16.to_be_bytes()); // display_center_y
        payload[16..18].copy_from_slice(&320u16.to_be_bytes()); // af_width
        payload[18..20].copy_from_slice(&240u16.to_be_bytes()); // af_height
        payload[20..22].copy_from_slice(&4000u16.to_be_bytes()); // af_center_x
        payload[22..24].copy_from_slice(&2700u16.to_be_bytes()); // af_center_y
        payload[D850_LV_FOCUS_STATE_OFFSET] = 2; // focused
        payload.extend_from_slice(MINIMAL_JPEG);

        let frame = parse_live_view_frame(&payload).unwrap();
        let info = frame.parse_d850_header().unwrap();
        assert_eq!(info.jpeg_width, 640);
        assert_eq!(info.jpeg_height, 426);
        assert_eq!(info.frame_width, 8256);
        assert_eq!(info.frame_height, 5504);
        assert_eq!(info.af_width, 320);
        assert_eq!(info.af_height, 240);
        assert_eq!(info.af_center_x, 4000);
        assert_eq!(info.af_center_y, 2700);
        assert_eq!(info.focus_state, 2);
        assert!(info.zoom_active);
    }

    #[test]
    fn parse_d850_header_returns_none_for_legacy_header() {
        let mut payload = vec![0u8; 128];
        payload.extend_from_slice(MINIMAL_JPEG);

        let frame = parse_live_view_frame(&payload).unwrap();
        assert_eq!(frame.parse_d850_header(), None);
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

    #[test]
    fn converts_live_view_size_enum() {
        assert_eq!(LiveViewSize::try_from(1).unwrap(), LiveViewSize::Qvga);
        assert_eq!(LiveViewSize::try_from(2).unwrap(), LiveViewSize::Vga);
        assert_eq!(LiveViewSize::try_from(3).unwrap(), LiveViewSize::Xga);
        assert_eq!(LiveViewSize::Xga.dimensions(), (1024, 768));
        assert!(LiveViewSize::try_from(0).is_err());
        assert_eq!(LensDriveDirection::Closer as u32, 1);
        assert_eq!(LensDriveDirection::Farther as u32, 2);
    }
}
