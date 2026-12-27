use core::fmt;

use crate::error::PtpError;

/// PTP USB bulk container type (ISO 15740 / USB Still Image Capture Class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum ContainerType {
    Command = 0x0001,
    Data = 0x0002,
    Response = 0x0003,
    Event = 0x0004,
}

impl TryFrom<u16> for ContainerType {
    type Error = PtpError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            0x0001 => Ok(Self::Command),
            0x0002 => Ok(Self::Data),
            0x0003 => Ok(Self::Response),
            0x0004 => Ok(Self::Event),
            other => Err(PtpError::InvalidContainerType(other)),
        }
    }
}

/// Standard PTP (0x1000–0x1FFF) and vendor-extension (0x9000–0x9FFF) operation codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationCode(pub u16);

impl OperationCode {
    pub const GET_DEVICE_INFO: Self = Self(0x1001);
    pub const OPEN_SESSION: Self = Self(0x1002);
    pub const CLOSE_SESSION: Self = Self(0x1003);
    pub const GET_STORAGE_IDS: Self = Self(0x1004);
    pub const GET_DEVICE_PROP_DESC: Self = Self(0x1014);
    pub const GET_DEVICE_PROP_VALUE: Self = Self(0x1015);
    pub const SET_DEVICE_PROP_VALUE: Self = Self(0x1016);

    /// Returns a human-readable name for standard ISO 15740 operations.
    #[must_use]
    pub const fn standard_name(self) -> Option<&'static str> {
        match self.0 {
            0x1001 => Some("GetDeviceInfo"),
            0x1002 => Some("OpenSession"),
            0x1003 => Some("CloseSession"),
            0x1004 => Some("GetStorageIDs"),
            0x1005 => Some("GetStorageInfo"),
            0x1006 => Some("GetNumObjects"),
            0x1007 => Some("GetObjectHandles"),
            0x1008 => Some("GetObjectInfo"),
            0x1009 => Some("GetObject"),
            0x100A => Some("GetThumb"),
            0x100B => Some("DeleteObject"),
            0x100E => Some("InitiateCapture"),
            0x1014 => Some("GetDevicePropDesc"),
            0x1015 => Some("GetDevicePropValue"),
            0x1016 => Some("SetDevicePropValue"),
            0x1017 => Some("ResetDevicePropValue"),
            _ => None,
        }
    }
}

impl fmt::Display for OperationCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.standard_name() {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

/// PTP response code returned in a Response container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResponseCode(pub u16);

impl ResponseCode {
    pub const OK: Self = Self(0x2001);
    pub const GENERAL_ERROR: Self = Self(0x2002);
    pub const SESSION_NOT_OPEN: Self = Self(0x2003);
    pub const INVALID_TRANSACTION_ID: Self = Self(0x2004);
    pub const OPERATION_NOT_SUPPORTED: Self = Self(0x2005);
    pub const PARAMETER_NOT_SUPPORTED: Self = Self(0x2006);
    pub const DEVICE_BUSY: Self = Self(0x2019);
    pub const INVALID_PARAMETER: Self = Self(0x201D);
    pub const SESSION_ALREADY_OPEN: Self = Self(0x201E);

    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.0 == Self::OK.0
    }

    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        match self.0 {
            0x2001 => Some("OK"),
            0x2002 => Some("GeneralError"),
            0x2003 => Some("SessionNotOpen"),
            0x2004 => Some("InvalidTransactionID"),
            0x2005 => Some("OperationNotSupported"),
            0x2006 => Some("ParameterNotSupported"),
            0x2019 => Some("DeviceBusy"),
            0x201D => Some("InvalidParameter"),
            0x201E => Some("SessionAlreadyOpen"),
            _ => None,
        }
    }
}

impl fmt::Display for ResponseCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name().or_else(|| crate::nikon::response_name(*self)) {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}
