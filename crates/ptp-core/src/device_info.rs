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

/// Bounds-checked little-endian cursor for PTP dataset payloads.
struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], PtpError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(PtpError::UnexpectedEof)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(PtpError::UnexpectedEof)?;
        self.offset = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, PtpError> {
        let b = self.take(1)?;
        b.first().copied().ok_or(PtpError::UnexpectedEof)
    }

    fn read_u16(&mut self) -> Result<u16, PtpError> {
        let b: [u8; 2] = self
            .take(2)?
            .try_into()
            .map_err(|_| PtpError::UnexpectedEof)?;
        Ok(u16::from_le_bytes(b))
    }

    fn read_u32(&mut self) -> Result<u32, PtpError> {
        let b: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| PtpError::UnexpectedEof)?;
        Ok(u32::from_le_bytes(b))
    }

    /// Reads a PTP array: `u32` element count followed by `count` little-endian `u16` values.
    fn read_u16_array(&mut self) -> Result<Box<[u16]>, PtpError> {
        let count = usize::try_from(self.read_u32()?).map_err(|_| PtpError::UnexpectedEof)?;
        let byte_len = count.checked_mul(2).ok_or(PtpError::UnexpectedEof)?;
        let raw = self.take(byte_len)?;

        let mut out = Vec::with_capacity(count);
        for &arr in raw.as_chunks::<2>().0 {
            out.push(u16::from_le_bytes(arr));
        }
        Ok(out.into_boxed_slice())
    }

    /// Reads a PTP string: `u8` UTF-16 code-unit count (including trailing NUL),
    /// followed by that many little-endian `u16` code units.
    fn read_ptp_string(&mut self) -> Result<String, PtpError> {
        let num_chars = usize::from(self.read_u8()?);
        if num_chars == 0 {
            return Ok(String::new());
        }
        let byte_len = num_chars.checked_mul(2).ok_or(PtpError::UnexpectedEof)?;
        let raw = self.take(byte_len)?;

        let mut units = Vec::with_capacity(num_chars);
        for &arr in raw.as_chunks::<2>().0 {
            units.push(u16::from_le_bytes(arr));
        }
        if units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16(&units).map_err(|_| PtpError::InvalidUtf16)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn push_ptp_string(out: &mut Vec<u8>, s: &str) {
        if s.is_empty() {
            out.push(0);
            return;
        }
        let units: Vec<u16> = s.encode_utf16().chain(core::iter::once(0)).collect();
        out.push(u8::try_from(units.len()).unwrap());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }

    fn push_u16_array(out: &mut Vec<u8>, items: &[u16]) {
        out.extend_from_slice(&u32::try_from(items.len()).unwrap().to_le_bytes());
        for &item in items {
            out.extend_from_slice(&item.to_le_bytes());
        }
    }

    #[test]
    fn parses_device_info_dataset() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&100u16.to_le_bytes()); // standard_version 1.00
        raw.extend_from_slice(&0x0000_000Au32.to_le_bytes()); // vendor_extension_id (Nikon)
        raw.extend_from_slice(&100u16.to_le_bytes()); // vendor_extension_version
        push_ptp_string(&mut raw, "Nikon PTP Extensions");
        raw.extend_from_slice(&0u16.to_le_bytes()); // functional_mode
        push_u16_array(&mut raw, &[0x1001, 0x1002, 0x9201, 0x9203]);
        push_u16_array(&mut raw, &[0x4002, 0x4006]);
        push_u16_array(&mut raw, &[0x5001, 0x500F]);
        push_u16_array(&mut raw, &[0x3801]);
        push_u16_array(&mut raw, &[0x3801, 0x3000]);
        push_ptp_string(&mut raw, "Nikon Corporation");
        push_ptp_string(&mut raw, "D850");
        push_ptp_string(&mut raw, "V1.31");
        push_ptp_string(&mut raw, "1234567");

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
