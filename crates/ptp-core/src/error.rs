use core::fmt;

use crate::codes::ResponseCode;

/// Errors returned by PTP wire encoding, decoding, and protocol validation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PtpError {
    /// Input buffer ended before the expected field or container completed.
    UnexpectedEof,
    /// Container length field was smaller than the 12-byte PTP header.
    InvalidContainerLength(u32),
    /// Container type field was not one of Command (1), Data (2), Response (3), or Event (4).
    InvalidContainerType(u16),
    /// Received a container of a different type than expected for the current phase.
    UnexpectedContainerType { expected: u16, actual: u16 },
    /// Container transaction ID did not match the active command.
    TransactionIdMismatch { expected: u32, actual: u32 },
    /// A PTP UTF-16LE string contained invalid surrogate code units.
    InvalidUtf16,
    /// A PTP string exceeded the 255 UTF-16 code-unit wire limit (including NUL terminator).
    StringTooLong(usize),
    /// A payload or array length exceeded the 32-bit PTP wire representation.
    LengthOverflow(usize),
    /// More than 5 command parameters were supplied (PTP allows at most 5).
    TooManyParameters(usize),
    /// Encountered an unsupported or unknown PTP data type code.
    UnsupportedDataType(u16),
    /// Invalid property access mode byte (expected 0 = read-only, 1 = read-write).
    InvalidAccessMode(u8),
    /// Invalid property form flag byte (expected 0 = none, 1 = range, 2 = enum).
    InvalidFormFlag(u8),
    /// Failed to parse a textual property value for the requested PTP data type.
    InvalidPropertyValue {
        data_type: u16,
        reason: &'static str,
    },
    /// The camera returned a non-OK response code.
    DeviceResponse(ResponseCode),
    /// A Nikon Live View payload did not contain a valid JPEG frame.
    InvalidLiveViewFrame,
}

impl fmt::Display for PtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("unexpected end of PTP buffer"),
            Self::InvalidContainerLength(len) => {
                write!(f, "invalid PTP container length: {len} (minimum is 12)")
            }
            Self::InvalidContainerType(ty) => write!(f, "invalid PTP container type: 0x{ty:04x}"),
            Self::UnexpectedContainerType { expected, actual } => {
                write!(
                    f,
                    "unexpected PTP container type: expected 0x{expected:04x}, got 0x{actual:04x}"
                )
            }
            Self::TransactionIdMismatch { expected, actual } => {
                write!(
                    f,
                    "PTP transaction ID mismatch: expected {expected}, got {actual}"
                )
            }
            Self::InvalidUtf16 => f.write_str("invalid UTF-16LE string in PTP dataset"),
            Self::StringTooLong(len) => {
                write!(f, "PTP string too long: {len} UTF-16 code units (max 255)")
            }
            Self::LengthOverflow(len) => {
                write!(f, "PTP length exceeds u32 range: {len}")
            }
            Self::TooManyParameters(count) => {
                write!(f, "too many PTP command parameters: {count} (max 5)")
            }
            Self::UnsupportedDataType(code) => {
                write!(f, "unsupported PTP data type: 0x{code:04X}")
            }
            Self::InvalidAccessMode(mode) => {
                write!(f, "invalid PTP property access mode: 0x{mode:02X}")
            }
            Self::InvalidFormFlag(flag) => {
                write!(f, "invalid PTP property form flag: 0x{flag:02X}")
            }
            Self::InvalidPropertyValue { data_type, reason } => {
                write!(
                    f,
                    "invalid property value for data type 0x{data_type:04X}: {reason}"
                )
            }
            Self::DeviceResponse(code) => write!(f, "PTP device returned {code}"),
            Self::InvalidLiveViewFrame => {
                f.write_str("Nikon Live View payload did not contain a valid JPEG frame")
            }
        }
    }
}

impl std::error::Error for PtpError {}
