//! Nikon vendor-specific PTP extension codes (0x9000–0x9FFF).

use crate::codes::OperationCode;

/// USB Vendor ID for Nikon Corporation.
pub const VENDOR_ID: u16 = 0x04B0;

pub const INITIATE_CAPTURE_REC_IN_SDRAM: OperationCode = OperationCode(0x90C0);
pub const GET_EVENT: OperationCode = OperationCode(0x90C7);
pub const DEVICE_READY: OperationCode = OperationCode(0x90C8);
pub const START_LIVE_VIEW: OperationCode = OperationCode(0x9201);
pub const END_LIVE_VIEW: OperationCode = OperationCode(0x9202);
pub const GET_LIVE_VIEW_IMAGE: OperationCode = OperationCode(0x9203);
pub const DRIVE_LENS: OperationCode = OperationCode(0x9204);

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
