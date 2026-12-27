use crate::cursor::Cursor;
use crate::error::PtpError;

/// Decoded ISO 15740 `DeviceInfo` dataset returned by `GetDeviceInfo` (`0x1001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub standard_version: u16,
    pub vendor_extension_id: u32,
    pub vendor_extension_version: u16,
    pub vendor_extension_desc: String,
    pub functional_mode: u16,
    pub operations_supported: Box<[u16]>,
    pub events_supported: Box<[u16]>,
    pub device_properties_supported: Box<[u16]>,
    pub capture_formats: Box<[u16]>,
    pub image_formats: Box<[u16]>,
    pub manufacturer: String,
    pub model: String,
    pub device_version: String,
    pub serial_number: String,
}

impl DeviceInfo {
    /// Parses a raw PTP `DeviceInfo` payload (without the 12-byte Data container header).
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let mut cursor = Cursor::new(bytes);

        let standard_version = cursor.read_u16()?;
        let vendor_extension_id = cursor.read_u32()?;
        let vendor_extension_version = cursor.read_u16()?;
        let vendor_extension_desc = cursor.read_ptp_string()?;
        let functional_mode = cursor.read_u16()?;
        let operations_supported = cursor.read_u16_array()?;
        let events_supported = cursor.read_u16_array()?;
        let device_properties_supported = cursor.read_u16_array()?;
        let capture_formats = cursor.read_u16_array()?;
        let image_formats = cursor.read_u16_array()?;
        let manufacturer = cursor.read_ptp_string()?;
        let model = cursor.read_ptp_string()?;
        let device_version = cursor.read_ptp_string()?;
        let serial_number = cursor.read_ptp_string()?;

        Ok(Self {
            standard_version,
            vendor_extension_id,
            vendor_extension_version,
            vendor_extension_desc,
            functional_mode,
            operations_supported,
            events_supported,
            device_properties_supported,
            capture_formats,
            image_formats,
            manufacturer,
            model,
            device_version,
            serial_number,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::cursor::{encode_ptp_string, encode_u16, encode_u16_array, encode_u32};

    #[test]
    fn parses_device_info_dataset() {
        let mut raw = Vec::new();
        encode_u16(100, &mut raw); // standard_version 1.00
        encode_u32(0x0000_000A, &mut raw); // vendor_extension_id (Nikon)
        encode_u16(100, &mut raw); // vendor_extension_version
        encode_ptp_string("Nikon PTP Extensions", &mut raw).unwrap();
        encode_u16(0, &mut raw); // functional_mode
        encode_u16_array(&[0x1001, 0x1002, 0x9201, 0x9203], &mut raw).unwrap();
        encode_u16_array(&[0x4002, 0x4006], &mut raw).unwrap();
        encode_u16_array(&[0x5001, 0x500F], &mut raw).unwrap();
        encode_u16_array(&[0x3801], &mut raw).unwrap();
        encode_u16_array(&[0x3801, 0x3000], &mut raw).unwrap();
        encode_ptp_string("Nikon Corporation", &mut raw).unwrap();
        encode_ptp_string("D850", &mut raw).unwrap();
        encode_ptp_string("V1.31", &mut raw).unwrap();
        encode_ptp_string("1234567", &mut raw).unwrap();

        let info = DeviceInfo::parse(&raw).unwrap();
        assert_eq!(info.standard_version, 100);
        assert_eq!(info.vendor_extension_id, 0x0000_000A);
        assert_eq!(info.vendor_extension_desc, "Nikon PTP Extensions");
        assert_eq!(
            info.operations_supported.as_ref(),
            &[0x1001, 0x1002, 0x9201, 0x9203]
        );
        assert_eq!(info.manufacturer, "Nikon Corporation");
        assert_eq!(info.model, "D850");
        assert_eq!(info.device_version, "V1.31");
        assert_eq!(info.serial_number, "1234567");
    }

    #[test]
    fn rejects_truncated_device_info() {
        assert_eq!(
            DeviceInfo::parse(&[0u8; 5]).unwrap_err(),
            PtpError::UnexpectedEof
        );
    }
}
