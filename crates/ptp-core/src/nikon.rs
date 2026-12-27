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
/// White balance color temperature in Kelvin (`2500`–`10000`, step `10` on D850).
pub const WB_COLOR_TEMP: DevicePropCode = DevicePropCode(0xD01E);
/// Auto ISO sensitivity control (`0` = Off, `1` = On).
pub const ISO_AUTO: DevicePropCode = DevicePropCode(0xD054);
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
/// Nikon application mode (`0` = normal, `1` = PC control).
pub const APPLICATION_MODE: DevicePropCode = DevicePropCode(0xD1F0);
/// Active Picture Control item (`1`–`8` presets, `101`–`109` optional, `201`–`209` custom).
pub const ACTIVE_PIC_CTRL_ITEM: DevicePropCode = DevicePropCode(0xD200);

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
    pub display_width: u16,
    pub display_height: u16,
    pub display_center_x: u16,
    pub display_center_y: u16,
    pub af_width: u16,
    pub af_height: u16,
    pub af_center_x: u16,
    pub af_center_y: u16,
    pub focus_state: u8,
    pub zoom_active: bool,
}

impl LiveViewHeaderInfo {
    /// Resolves the active display crop window `(crop_left, crop_top, disp_w, disp_h)`
    /// in sensor coordinates, falling back to the full sensor frame when display
    /// dimensions are zero or at least as large as the frame. Returns `None` if the
    /// sensor frame has zero width or height.
    const fn active_crop(self) -> Option<(u16, u16, u16, u16)> {
        if self.frame_width == 0 || self.frame_height == 0 {
            return None;
        }
        let disp_w = if self.display_width == 0 || self.display_width >= self.frame_width {
            self.frame_width
        } else {
            self.display_width
        };
        let disp_h = if self.display_height == 0 || self.display_height >= self.frame_height {
            self.frame_height
        } else {
            self.display_height
        };
        let max_left = self.frame_width.saturating_sub(disp_w);
        let max_top = self.frame_height.saturating_sub(disp_h);
        let raw_left = self.display_center_x.saturating_sub(disp_w / 2);
        let raw_top = self.display_center_y.saturating_sub(disp_h / 2);
        let crop_left = if raw_left < max_left {
            raw_left
        } else {
            max_left
        };
        let crop_top = if raw_top < max_top { raw_top } else { max_top };
        Some((crop_left, crop_top, disp_w, disp_h))
    }

    /// Maps normalized viewfinder coordinates `(u, v)` in `[0.0, 1.0]` into
    /// sensor pixel coordinates `(x, y)` inside `(0..frame_width, 0..frame_height)`,
    /// accounting for active Live View zoom crop and optional horizontal mirroring.
    ///
    /// Non-finite inputs (`NaN`, `±∞`) are sanitized to `0.5`. Returns `(0, 0)`
    /// if `frame_width == 0 || frame_height == 0`.
    #[must_use]
    pub fn normalized_to_sensor(self, u: f32, v: f32, mirrored: bool) -> (u32, u32) {
        let Some((crop_left, crop_top, disp_w, disp_h)) = self.active_crop() else {
            return (0, 0);
        };
        let u = if u.is_finite() {
            u.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let v = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let u = if mirrored { 1.0 - u } else { u };

        let max_x = f64::from(self.frame_width.saturating_sub(1));
        let max_y = f64::from(self.frame_height.saturating_sub(1));
        let x_f = (f64::from(crop_left) + f64::from(u) * f64::from(disp_w))
            .round()
            .clamp(0.0, max_x);
        let y_f = (f64::from(crop_top) + f64::from(v) * f64::from(disp_h))
            .round()
            .clamp(0.0, max_y);

        // Value is finite, non-negative, and clamped to `u16::MAX - 1`.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let coords = (x_f as u32, y_f as u32);
        coords
    }

    /// Projects the AF reticle rectangle from sensor coordinates into normalized
    /// `[0.0, 1.0]` `(left, top, width, height)` coordinates within the active
    /// Live View crop window, flipping horizontally when `mirrored` is true.
    ///
    /// Returns `None` if frame or AF dimensions are zero or if the AF rectangle
    /// lies completely outside the active crop window.
    #[must_use]
    pub fn af_rect_normalized(self, mirrored: bool) -> Option<(f32, f32, f32, f32)> {
        if self.af_width == 0 || self.af_height == 0 {
            return None;
        }
        let (crop_left, crop_top, disp_w, disp_h) = self.active_crop()?;

        let half_w = f64::from(self.af_width) * 0.5;
        let half_h = f64::from(self.af_height) * 0.5;
        let af_left = f64::from(self.af_center_x) - half_w;
        let af_right = f64::from(self.af_center_x) + half_w;
        let af_top = f64::from(self.af_center_y) - half_h;
        let af_bottom = f64::from(self.af_center_y) + half_h;

        let crop_l = f64::from(crop_left);
        let crop_t = f64::from(crop_top);
        let crop_w = f64::from(disp_w);
        let crop_h = f64::from(disp_h);
        let crop_r = crop_l + crop_w;
        let crop_b = crop_t + crop_h;

        if af_right <= crop_l || af_left >= crop_r || af_bottom <= crop_t || af_top >= crop_b {
            return None;
        }

        let vis_left = af_left.max(crop_l);
        let vis_right = af_right.min(crop_r);
        let vis_top = af_top.max(crop_t);
        let vis_bottom = af_bottom.min(crop_b);

        let mut left = ((vis_left - crop_l) / crop_w).clamp(0.0, 1.0);
        let top = ((vis_top - crop_t) / crop_h).clamp(0.0, 1.0);
        let width = ((vis_right - vis_left) / crop_w).clamp(0.0, 1.0);
        let height = ((vis_bottom - vis_top) / crop_h).clamp(0.0, 1.0);

        if mirrored {
            left = (1.0 - left - width).clamp(0.0, 1.0);
        }

        #[allow(clippy::cast_possible_truncation)]
        Some((left as f32, top as f32, width as f32, height as f32))
    }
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
        let display_center_x = cursor.read_u16_be().ok()?;
        let display_center_y = cursor.read_u16_be().ok()?;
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
            display_width,
            display_height,
            display_center_x,
            display_center_y,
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
        0xD01E => Some("Nikon::WhiteBalanceColorTemperature"),
        0xD054 => Some("Nikon::IsoAuto"),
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
        0xD1F0 => Some("Nikon::ApplicationMode"),
        0xD200 => Some("Nikon::ActivePicCtrlItem"),
        _ => None,
    }
}

/// Decodes a Nikon `eNkMAIDLiveViewProhibit` (`0xD1A4`) bitmask into
/// human-readable reasons why Live View is prohibited.
///
/// Guarantees a non-empty list whenever `bits != 0` by falling back to
/// `"Camera condition prevents operation"` for unknown bitmasks.
#[must_use]
pub fn decode_live_view_prohibit(bits: u32) -> Vec<&'static str> {
    const FLAGS: [(u32, &str); 14] = [
        (0x0000_0001, "Memory card error or writing data"),
        (0x0000_0004, "Shooting sequence or buffer flush in progress"),
        (0x0000_0010, "Camera button or menu operation is active"),
        (0x0000_0020, "Lens aperture ring error (FEE)"),
        (0x0000_0040, "Shutter speed is set to Bulb or Time"),
        (0x0000_0080, "Mirror Up (Mup) release mode is active"),
        (0x0000_0100, "Battery level is too low"),
        (0x0000_0200, "TTL flash or metering state conflict"),
        (0x0000_0400, "Aperture ring is not locked at minimum aperture"),
        (0x0000_0800, "Non-CPU lens restriction"),
        (0x0000_1000, "SDRAM image buffer is full or busy"),
        (0x0000_2000, "Mirror mode conflict"),
        (0x0000_4000, "Memory card missing, locked, or error"),
        (0x0000_8000, "Capture is currently in progress"),
    ];
    decode_prohibit_flags(bits, &FLAGS)
}

/// Decodes a Nikon `eNkMAIDMovRecInCardProhibit` (`0xD0A4` / `0xD1A9`) bitmask
/// into human-readable reasons why movie recording is prohibited.
///
/// Guarantees a non-empty list whenever `bits != 0` by falling back to
/// `"Camera condition prevents operation"` for unknown bitmasks.
#[must_use]
pub fn decode_movie_prohibit(bits: u32) -> Vec<&'static str> {
    const FLAGS: [(u32, &str); 10] = [
        (0x0000_0001, "No memory card inserted"),
        (0x0000_0002, "Memory card error"),
        (0x0000_0004, "Memory card is not formatted"),
        (0x0000_0008, "Memory card is full"),
        (0x0000_0080, "Camera is still writing to the memory card"),
        (0x0000_0100, "Data transfer to PC is in progress"),
        (0x0000_0200, "Movie data remains in camera buffer"),
        (0x0000_0400, "Movie recording is already in progress"),
        (0x0000_0800, "Memory card is write-protected"),
        (0x0000_1000, "Live View is zoomed in — zoom back out to 1×"),
    ];
    decode_prohibit_flags(bits, &FLAGS)
}

fn decode_prohibit_flags(bits: u32, flags: &[(u32, &'static str)]) -> Vec<&'static str> {
    if bits == 0 {
        return Vec::new();
    }
    let mut reasons = Vec::new();
    for &(mask, reason) in flags {
        if bits & mask != 0 {
            reasons.push(reason);
        }
    }
    if reasons.is_empty() {
        reasons.push("Camera condition prevents operation");
    }
    reasons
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
        assert_eq!(info.display_width, 4128);
        assert_eq!(info.display_height, 2752);
        assert_eq!(info.display_center_x, 4128);
        assert_eq!(info.display_center_y, 2752);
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

    #[test]
    fn maps_normalized_coordinates_with_zoom_mirror_and_non_finite() {
        let unzoomed = LiveViewHeaderInfo {
            jpeg_width: 1024,
            jpeg_height: 680,
            frame_width: 8256,
            frame_height: 5504,
            display_width: 8256,
            display_height: 5504,
            display_center_x: 4128,
            display_center_y: 2752,
            af_width: 400,
            af_height: 300,
            af_center_x: 4128,
            af_center_y: 2752,
            focus_state: 2,
            zoom_active: false,
        };
        assert_eq!(unzoomed.normalized_to_sensor(0.0, 0.0, false), (0, 0));
        assert_eq!(unzoomed.normalized_to_sensor(1.0, 1.0, false), (8255, 5503));
        assert_eq!(unzoomed.normalized_to_sensor(0.5, 0.5, false), (4128, 2752));
        assert_eq!(unzoomed.normalized_to_sensor(0.25, 0.5, true), (6192, 2752));
        // Non-finite and out-of-range inputs are sanitized safely.
        assert_eq!(
            unzoomed.normalized_to_sensor(f32::NAN, f32::INFINITY, false),
            (4128, 2752)
        );
        assert_eq!(
            unzoomed.normalized_to_sensor(f32::NEG_INFINITY, f32::NAN, true),
            (4128, 2752)
        );
        assert_eq!(unzoomed.normalized_to_sensor(-5.0, 99.0, false), (0, 5503));

        // Zero-width/zero-height frame returns (0, 0) safely.
        let zero_frame = LiveViewHeaderInfo {
            frame_width: 0,
            frame_height: 0,
            ..unzoomed
        };
        assert_eq!(zero_frame.normalized_to_sensor(0.5, 0.5, false), (0, 0));
        assert_eq!(zero_frame.af_rect_normalized(false), None);

        // Display dimensions of 0 fall back to full frame.
        let zero_disp = LiveViewHeaderInfo {
            display_width: 0,
            display_height: 0,
            display_center_x: 100,
            display_center_y: 100,
            ..unzoomed
        };
        assert_eq!(zero_disp.normalized_to_sensor(0.0, 0.0, false), (0, 0));
        assert_eq!(zero_disp.normalized_to_sensor(1.0, 1.0, false), (8255, 5503));

        // Zoomed window clamped near right/bottom edge: center 8000, width 4128 -> crop_left = 4128.
        let zoomed_edge = LiveViewHeaderInfo {
            display_width: 4128,
            display_height: 2752,
            display_center_x: 8000,
            display_center_y: 5400,
            zoom_active: true,
            ..unzoomed
        };
        assert_eq!(zoomed_edge.normalized_to_sensor(0.0, 0.0, false), (4128, 2752));
        assert_eq!(zoomed_edge.normalized_to_sensor(1.0, 1.0, false), (8255, 5503));
        assert_eq!(zoomed_edge.normalized_to_sensor(0.0, 0.0, true), (8255, 2752));
        assert_eq!(zoomed_edge.normalized_to_sensor(1.0, 0.0, true), (4128, 2752));
    }

    #[test]
    fn projects_af_rect_normalized_across_zoom_mirror_and_clipping() {
        let info = LiveViewHeaderInfo {
            jpeg_width: 1024,
            jpeg_height: 680,
            frame_width: 1000,
            frame_height: 500,
            display_width: 1000,
            display_height: 500,
            display_center_x: 500,
            display_center_y: 250,
            af_width: 200,
            af_height: 100,
            af_center_x: 300, // [200..400] -> left 0.2, width 0.2
            af_center_y: 200, // [150..250] -> top 0.3, height 0.2
            focus_state: 2,
            zoom_active: false,
        };
        let (l, t, w, h) = info.af_rect_normalized(false).unwrap();
        assert!((l - 0.2).abs() < 1e-5);
        assert!((t - 0.3).abs() < 1e-5);
        assert!((w - 0.2).abs() < 1e-5);
        assert!((h - 0.2).abs() < 1e-5);

        let (ml, mt, mw, mh) = info.af_rect_normalized(true).unwrap();
        assert!((ml - 0.6).abs() < 1e-5);
        assert!((mt - 0.3).abs() < 1e-5);
        assert!((mw - 0.2).abs() < 1e-5);
        assert!((mh - 0.2).abs() < 1e-5);

        // Zoomed crop [250..750] x [125..375]: AF [200..400] clips to [250..400] (width 150/500 = 0.3).
        let zoomed = LiveViewHeaderInfo {
            display_width: 500,
            display_height: 250,
            display_center_x: 500,
            display_center_y: 250,
            zoom_active: true,
            ..info
        };
        let (zl, zt, zw, zh) = zoomed.af_rect_normalized(false).unwrap();
        assert!((zl - 0.0).abs() < 1e-5);
        assert!((zt - 0.1).abs() < 1e-5);
        assert!((zw - 0.3).abs() < 1e-5);
        assert!((zh - 0.4).abs() < 1e-5);

        // Completely outside active crop returns None.
        let outside = LiveViewHeaderInfo {
            af_center_x: 50,
            af_width: 100, // [0..100], completely left of 250
            ..zoomed
        };
        assert_eq!(outside.af_rect_normalized(false), None);

        // Zero AF dimensions return None.
        let zero_af = LiveViewHeaderInfo {
            af_width: 0,
            ..info
        };
        assert_eq!(zero_af.af_rect_normalized(false), None);
    }

    #[test]
    fn decodes_live_view_and_movie_prohibit_bitmasks() {
        assert_eq!(decode_live_view_prohibit(0), [] as [&str; 0]);
        assert_eq!(decode_movie_prohibit(0), [] as [&str; 0]);

        let lv_multi = decode_live_view_prohibit(0x0000_0080 | 0x0000_0100);
        assert_eq!(lv_multi.len(), 2);
        assert!(lv_multi[0].contains("Mirror Up"));
        assert!(lv_multi[1].contains("Battery"));

        let lv_unknown = decode_live_view_prohibit(0x8000_0000);
        assert_eq!(lv_unknown, vec!["Camera condition prevents operation"]);

        let mov_multi = decode_movie_prohibit(0x0000_0001 | 0x0000_1000);
        assert_eq!(mov_multi.len(), 2);
        assert!(mov_multi[0].contains("No memory card"));
        assert!(mov_multi[1].contains("zoomed in"));

        let mov_unknown = decode_movie_prohibit(0x4000_0000);
        assert_eq!(mov_unknown, vec!["Camera condition prevents operation"]);
    }

    #[test]
    fn names_new_d850_properties() {
        assert_eq!(
            prop_name(WB_COLOR_TEMP),
            Some("Nikon::WhiteBalanceColorTemperature")
        );
        assert_eq!(prop_name(ISO_AUTO), Some("Nikon::IsoAuto"));
        assert_eq!(prop_name(APPLICATION_MODE), Some("Nikon::ApplicationMode"));
        assert_eq!(
            prop_name(ACTIVE_PIC_CTRL_ITEM),
            Some("Nikon::ActivePicCtrlItem")
        );
    }
}
