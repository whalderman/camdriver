use core::fmt;

use crate::error::PtpError;
use crate::nikon;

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

/// Standard PTP (`0x1000`–`0x1FFF`) and vendor-extension (`0x9000`–`0x9FFF`) operation codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationCode(pub u16);

impl OperationCode {
    pub const GET_DEVICE_INFO: Self = Self(0x1001);
    pub const OPEN_SESSION: Self = Self(0x1002);
    pub const CLOSE_SESSION: Self = Self(0x1003);
    pub const GET_STORAGE_IDS: Self = Self(0x1004);
    pub const GET_STORAGE_INFO: Self = Self(0x1005);
    pub const GET_NUM_OBJECTS: Self = Self(0x1006);
    pub const GET_OBJECT_HANDLES: Self = Self(0x1007);
    pub const GET_OBJECT_INFO: Self = Self(0x1008);
    pub const GET_OBJECT: Self = Self(0x1009);
    pub const GET_THUMB: Self = Self(0x100A);
    pub const DELETE_OBJECT: Self = Self(0x100B);
    pub const INITIATE_CAPTURE: Self = Self(0x100E);
    pub const GET_DEVICE_PROP_DESC: Self = Self(0x1014);
    pub const GET_DEVICE_PROP_VALUE: Self = Self(0x1015);
    pub const SET_DEVICE_PROP_VALUE: Self = Self(0x1016);
    pub const RESET_DEVICE_PROP_VALUE: Self = Self(0x1017);
    pub const TERMINATE_OPEN_CAPTURE: Self = Self(0x1018);
    pub const GET_PARTIAL_OBJECT: Self = Self(0x101B);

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
            0x1018 => Some("TerminateOpenCapture"),
            0x101B => Some("GetPartialObject"),
            _ => None,
        }
    }
}

impl fmt::Display for OperationCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.standard_name().or_else(|| nikon::operation_name(*self)) {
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
    pub const INCOMPLETE_TRANSFER: Self = Self(0x2007);
    pub const INVALID_STORAGE_ID: Self = Self(0x2008);
    pub const INVALID_OBJECT_HANDLE: Self = Self(0x2009);
    pub const DEVICE_PROP_NOT_SUPPORTED: Self = Self(0x200A);
    pub const INVALID_OBJECT_FORMAT_CODE: Self = Self(0x200B);
    pub const STORE_FULL: Self = Self(0x200C);
    pub const OBJECT_WRITE_PROTECTED: Self = Self(0x200D);
    pub const STORE_READ_ONLY: Self = Self(0x200E);
    pub const ACCESS_DENIED: Self = Self(0x200F);
    pub const NO_THUMBNAIL_PRESENT: Self = Self(0x2010);
    pub const PARTIAL_DELETION: Self = Self(0x2012);
    pub const STORE_NOT_AVAILABLE: Self = Self(0x2013);
    pub const CAPTURE_ALREADY_TERMINATED: Self = Self(0x2018);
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
            0x2007 => Some("IncompleteTransfer"),
            0x2008 => Some("InvalidStorageID"),
            0x2009 => Some("InvalidObjectHandle"),
            0x200A => Some("DevicePropNotSupported"),
            0x200B => Some("InvalidObjectFormatCode"),
            0x200C => Some("StoreFull"),
            0x200D => Some("ObjectWriteProtected"),
            0x200E => Some("StoreReadOnly"),
            0x200F => Some("AccessDenied"),
            0x2010 => Some("NoThumbnailPresent"),
            0x2012 => Some("PartialDeletion"),
            0x2013 => Some("StoreNotAvailable"),
            0x2018 => Some("CaptureAlreadyTerminated"),
            0x2019 => Some("DeviceBusy"),
            0x201D => Some("InvalidParameter"),
            0x201E => Some("SessionAlreadyOpen"),
            _ => None,
        }
    }
}

impl fmt::Display for ResponseCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name().or_else(|| nikon::response_name(*self)) {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

/// Standard PTP (`0x4000`–`0x4FFF`) and vendor-extension (`0xC000`–`0xCFFF`) event codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventCode(pub u16);

impl EventCode {
    pub const OBJECT_ADDED: Self = Self(0x4002);
    pub const OBJECT_REMOVED: Self = Self(0x4003);
    pub const STORE_ADDED: Self = Self(0x4004);
    pub const STORE_REMOVED: Self = Self(0x4005);
    pub const DEVICE_PROP_CHANGED: Self = Self(0x4006);
    pub const OBJECT_INFO_CHANGED: Self = Self(0x4007);
    pub const DEVICE_INFO_CHANGED: Self = Self(0x4008);
    pub const REQUEST_OBJECT_TRANSFER: Self = Self(0x4009);
    pub const STORE_FULL: Self = Self(0x400A);
    pub const STORAGE_INFO_CHANGED: Self = Self(0x400C);
    pub const CAPTURE_COMPLETE: Self = Self(0x400D);

    /// Returns a human-readable name for standard ISO 15740 events.
    #[must_use]
    pub const fn standard_name(self) -> Option<&'static str> {
        match self.0 {
            0x4002 => Some("ObjectAdded"),
            0x4003 => Some("ObjectRemoved"),
            0x4004 => Some("StoreAdded"),
            0x4005 => Some("StoreRemoved"),
            0x4006 => Some("DevicePropChanged"),
            0x4007 => Some("ObjectInfoChanged"),
            0x4008 => Some("DeviceInfoChanged"),
            0x4009 => Some("RequestObjectTransfer"),
            0x400A => Some("StoreFull"),
            0x400C => Some("StorageInfoChanged"),
            0x400D => Some("CaptureComplete"),
            _ => None,
        }
    }
}

impl fmt::Display for EventCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.standard_name().or_else(|| nikon::event_name(*self)) {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

/// Standard PTP (`0x5000`–`0x5FFF`) and vendor-extension (`0xD000`–`0xDFFF`) device property codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DevicePropCode(pub u16);

impl DevicePropCode {
    pub const BATTERY_LEVEL: Self = Self(0x5001);
    pub const FUNCTIONAL_MODE: Self = Self(0x5002);
    pub const IMAGE_SIZE: Self = Self(0x5003);
    pub const COMPRESSION_SETTING: Self = Self(0x5004);
    pub const WHITE_BALANCE: Self = Self(0x5005);
    pub const F_NUMBER: Self = Self(0x5007);
    pub const FOCAL_LENGTH: Self = Self(0x5008);
    pub const FOCUS_DISTANCE: Self = Self(0x5009);
    pub const FOCUS_MODE: Self = Self(0x500A);
    pub const EXPOSURE_METERING_MODE: Self = Self(0x500B);
    pub const FLASH_MODE: Self = Self(0x500C);
    pub const EXPOSURE_TIME: Self = Self(0x500D);
    pub const EXPOSURE_PROGRAM_MODE: Self = Self(0x500E);
    pub const EXPOSURE_INDEX: Self = Self(0x500F);
    pub const EXPOSURE_BIAS_COMPENSATION: Self = Self(0x5010);
    pub const DATE_TIME: Self = Self(0x5011);
    pub const STILL_CAPTURE_MODE: Self = Self(0x5013);
    pub const BURST_NUMBER: Self = Self(0x5018);
    pub const FOCUS_METERING_MODE: Self = Self(0x501C);

    /// Returns a human-readable name for standard ISO 15740 device properties.
    #[must_use]
    pub const fn standard_name(self) -> Option<&'static str> {
        match self.0 {
            0x5001 => Some("BatteryLevel"),
            0x5002 => Some("FunctionalMode"),
            0x5003 => Some("ImageSize"),
            0x5004 => Some("CompressionSetting"),
            0x5005 => Some("WhiteBalance"),
            0x5007 => Some("FNumber"),
            0x5008 => Some("FocalLength"),
            0x5009 => Some("FocusDistance"),
            0x500A => Some("FocusMode"),
            0x500B => Some("ExposureMeteringMode"),
            0x500C => Some("FlashMode"),
            0x500D => Some("ExposureTime"),
            0x500E => Some("ExposureProgramMode"),
            0x500F => Some("ExposureIndex"),
            0x5010 => Some("ExposureBiasCompensation"),
            0x5011 => Some("DateTime"),
            0x5013 => Some("StillCaptureMode"),
            0x5018 => Some("BurstNumber"),
            0x501C => Some("FocusMeteringMode"),
            _ => None,
        }
    }

    /// Parses a CLI-friendly property alias (case-insensitive) or hexadecimal code (e.g. `"0x500F"`).
    #[must_use]
    pub fn from_alias(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            return u16::from_str_radix(hex, 16).ok().map(Self);
        }

        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "iso" => Some(Self::EXPOSURE_INDEX),
            "aperture" | "f-number" => Some(Self::F_NUMBER),
            "shutter" | "exposure-time" => Some(Self::EXPOSURE_TIME),
            "wb" | "white-balance" => Some(Self::WHITE_BALANCE),
            "wb-temp" | "kelvin" => Some(nikon::WB_COLOR_TEMP),
            "auto-iso" => Some(nikon::ISO_AUTO),
            "pic-ctrl" | "picture-control" => Some(nikon::ACTIVE_PIC_CTRL_ITEM),
            "exp-comp" => Some(Self::EXPOSURE_BIAS_COMPENSATION),
            "program" | "mode" => Some(Self::EXPOSURE_PROGRAM_MODE),
            "focus-mode" => Some(Self::FOCUS_MODE),
            "metering" => Some(Self::EXPOSURE_METERING_MODE),
            "flash" => Some(Self::FLASH_MODE),
            "battery" => Some(Self::BATTERY_LEVEL),
            "image-size" => Some(Self::IMAGE_SIZE),
            "compression" => Some(Self::COMPRESSION_SETTING),
            "still-mode" => Some(Self::STILL_CAPTURE_MODE),
            "burst" => Some(Self::BURST_NUMBER),
            "lv-af" | "live-view-af" => Some(nikon::LIVE_VIEW_AF_FOCUS),
            "lv-af-area" | "live-view-af-area" => Some(nikon::LIVE_VIEW_AF_AREA),
            "af-mode" => Some(nikon::AUTOFOCUS_MODE),
            "lv-selector" => Some(nikon::LIVE_VIEW_SELECTOR),
            "lv-size" => Some(nikon::LIVE_VIEW_IMAGE_SIZE),
            "lv-zoom" => Some(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO),
            "recording-media" => Some(nikon::RECORDING_MEDIA),
            _ => None,
        }
    }

    /// Returns the canonical short alias for commonly adjusted properties.
    #[must_use]
    pub const fn alias(self) -> Option<&'static str> {
        match self.0 {
            0x5001 => Some("battery"),
            0x5003 => Some("image-size"),
            0x5004 => Some("compression"),
            0x5005 => Some("wb"),
            0x5007 => Some("aperture"),
            0x500A => Some("focus-mode"),
            0x500B => Some("metering"),
            0x500C => Some("flash"),
            0x500D => Some("shutter"),
            0x500E => Some("program"),
            0x500F => Some("iso"),
            0x5010 => Some("exp-comp"),
            0x5013 => Some("still-mode"),
            0x5018 => Some("burst"),
            0xD01E => Some("wb-temp"),
            0xD054 => Some("auto-iso"),
            0xD05D => Some("lv-af-area"),
            0xD061 => Some("lv-af"),
            0xD10B => Some("recording-media"),
            0xD161 => Some("af-mode"),
            0xD1A3 => Some("lv-zoom"),
            0xD1A6 => Some("lv-selector"),
            0xD1AC => Some("lv-size"),
            0xD200 => Some("pic-ctrl"),
            _ => None,
        }
    }
}

impl fmt::Display for DevicePropCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.standard_name().or_else(|| nikon::prop_name(*self)) {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

/// Standard ISO 15740 object format codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectFormatCode(pub u16);

impl ObjectFormatCode {
    pub const UNDEFINED: Self = Self(0x3000);
    pub const ASSOCIATION: Self = Self(0x3001);
    pub const MOV: Self = Self(0x300D);
    /// Nikon NEF RAW files use the standard `Undefined` (`0x3000`) format code.
    pub const NEF_RAW: Self = Self(0x3000);
    pub const EXIF_JPEG: Self = Self(0x3801);
    pub const TIFF_EP: Self = Self(0x3802);
    pub const JFIF: Self = Self(0x3808);

    /// Returns a human-readable name for known object formats.
    #[must_use]
    pub const fn standard_name(self) -> Option<&'static str> {
        match self.0 {
            0x3000 => Some("Undefined"),
            0x3001 => Some("Association"),
            0x300D => Some("MOV"),
            0x3801 => Some("EXIF/JPEG"),
            0x3802 => Some("TIFF/EP"),
            0x3808 => Some("JFIF"),
            _ => None,
        }
    }
}

impl fmt::Display for ObjectFormatCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.standard_name() {
            Some(name) => write!(f, "0x{:04X} ({name})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_device_prop_aliases_and_hex() {
        assert_eq!(
            DevicePropCode::from_alias("iso"),
            Some(DevicePropCode::EXPOSURE_INDEX)
        );
        assert_eq!(
            DevicePropCode::from_alias("aperture"),
            Some(DevicePropCode::F_NUMBER)
        );
        assert_eq!(
            DevicePropCode::from_alias("f-number"),
            Some(DevicePropCode::F_NUMBER)
        );
        assert_eq!(
            DevicePropCode::from_alias("shutter"),
            Some(DevicePropCode::EXPOSURE_TIME)
        );
        assert_eq!(
            DevicePropCode::from_alias("exposure-time"),
            Some(DevicePropCode::EXPOSURE_TIME)
        );
        assert_eq!(
            DevicePropCode::from_alias("wb"),
            Some(DevicePropCode::WHITE_BALANCE)
        );
        assert_eq!(
            DevicePropCode::from_alias("white-balance"),
            Some(DevicePropCode::WHITE_BALANCE)
        );
        assert_eq!(
            DevicePropCode::from_alias("program"),
            Some(DevicePropCode::EXPOSURE_PROGRAM_MODE)
        );
        assert_eq!(
            DevicePropCode::from_alias("MODE"),
            Some(DevicePropCode::EXPOSURE_PROGRAM_MODE)
        );
        assert_eq!(
            DevicePropCode::from_alias("lv-size"),
            Some(nikon::LIVE_VIEW_IMAGE_SIZE)
        );
        assert_eq!(
            DevicePropCode::from_alias("lv-zoom"),
            Some(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)
        );
        assert_eq!(
            DevicePropCode::from_alias("recording-media"),
            Some(nikon::RECORDING_MEDIA)
        );
        assert_eq!(
            DevicePropCode::from_alias("wb-temp"),
            Some(nikon::WB_COLOR_TEMP)
        );
        assert_eq!(
            DevicePropCode::from_alias("kelvin"),
            Some(nikon::WB_COLOR_TEMP)
        );
        assert_eq!(
            DevicePropCode::from_alias("auto-iso"),
            Some(nikon::ISO_AUTO)
        );
        assert_eq!(
            DevicePropCode::from_alias("pic-ctrl"),
            Some(nikon::ACTIVE_PIC_CTRL_ITEM)
        );
        assert_eq!(
            DevicePropCode::from_alias("picture-control"),
            Some(nikon::ACTIVE_PIC_CTRL_ITEM)
        );
        assert_eq!(
            DevicePropCode::from_alias("0x500F"),
            Some(DevicePropCode::EXPOSURE_INDEX)
        );
        assert_eq!(
            DevicePropCode::from_alias("0xD1AC"),
            Some(nikon::LIVE_VIEW_IMAGE_SIZE)
        );
        assert_eq!(DevicePropCode::from_alias("nonexistent"), None);
        assert_eq!(DevicePropCode::from_alias("0xZZZZ"), None);

        assert_eq!(DevicePropCode::EXPOSURE_INDEX.alias(), Some("iso"));
        assert_eq!(nikon::LIVE_VIEW_IMAGE_SIZE.alias(), Some("lv-size"));
    }

    #[test]
    fn displays_standard_and_nikon_codes() {
        assert_eq!(
            OperationCode::GET_PARTIAL_OBJECT.to_string(),
            "0x101B (GetPartialObject)"
        );
        assert_eq!(
            nikon::START_MOVIE_REC_IN_CARD.to_string(),
            "0x920A (Nikon::StartMovieRecInCard)"
        );
        assert_eq!(
            ResponseCode::STORE_FULL.to_string(),
            "0x200C (StoreFull)"
        );
        assert_eq!(
            EventCode::CAPTURE_COMPLETE.to_string(),
            "0x400D (CaptureComplete)"
        );
        assert_eq!(
            nikon::OBJECT_ADDED_IN_SDRAM.to_string(),
            "0xC101 (Nikon::ObjectAddedInSDRAM)"
        );
        assert_eq!(
            DevicePropCode::F_NUMBER.to_string(),
            "0x5007 (FNumber)"
        );
        assert_eq!(
            nikon::LIVE_VIEW_IMAGE_SIZE.to_string(),
            "0xD1AC (Nikon::LiveViewImageSize)"
        );
        assert_eq!(
            ObjectFormatCode::EXIF_JPEG.to_string(),
            "0x3801 (EXIF/JPEG)"
        );
        assert_eq!(ObjectFormatCode::NEF_RAW, ObjectFormatCode::UNDEFINED);
    }
}
