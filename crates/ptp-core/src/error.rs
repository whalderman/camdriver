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
    /// More than 5 command parameters were supplied (PTP allows at most 5).
    TooManyParameters(usize),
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
            Self::TooManyParameters(count) => {
                write!(f, "too many PTP command parameters: {count} (max 5)")
            }
            Self::DeviceResponse(code) => write!(f, "PTP device returned {code}"),
            Self::InvalidLiveViewFrame => {
                f.write_str("Nikon Live View payload did not contain a valid JPEG frame")
            }
        }
    }
}

impl std::error::Error for PtpError {}
