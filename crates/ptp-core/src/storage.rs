//! ISO 15740 storage and object metadata dataset parsers.

use crate::codes::ObjectFormatCode;
use crate::cursor::Cursor;
use crate::error::PtpError;

/// Parses a PTP `AUINT16` dataset (such as `Nikon::GetVendorPropCodes` `0x90CA`).
pub fn parse_u16_array(bytes: &[u8]) -> Result<Box<[u16]>, PtpError> {
    let mut cursor = Cursor::new(bytes);
    cursor.read_u16_array()
}

/// Parses a PTP `AUINT32` dataset (such as `GetStorageIDs` or `GetObjectHandles`).
pub fn parse_u32_array(bytes: &[u8]) -> Result<Box<[u32]>, PtpError> {
    let mut cursor = Cursor::new(bytes);
    cursor.read_u32_array()
}

/// Decoded ISO 15740 `StorageInfo` dataset returned by `GetStorageInfo` (`0x1005`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageInfo {
    pub storage_type: u16,
    pub filesystem_type: u16,
    pub access_capability: u16,
    pub max_capacity: u64,
    pub free_space_in_bytes: u64,
    pub free_space_in_images: u32,
    pub storage_description: String,
    pub volume_label: String,
}

impl StorageInfo {
    /// Parses a raw PTP `StorageInfo` payload (without the 12-byte Data container header).
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let mut cursor = Cursor::new(bytes);

        Ok(Self {
            storage_type: cursor.read_u16()?,
            filesystem_type: cursor.read_u16()?,
            access_capability: cursor.read_u16()?,
            max_capacity: cursor.read_u64()?,
            free_space_in_bytes: cursor.read_u64()?,
            free_space_in_images: cursor.read_u32()?,
            storage_description: cursor.read_ptp_string()?,
            volume_label: cursor.read_ptp_string()?,
        })
    }
}

/// Decoded ISO 15740 `ObjectInfo` dataset returned by `GetObjectInfo` (`0x1008`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub storage_id: u32,
    pub object_format: ObjectFormatCode,
    pub protection_status: u16,
    pub object_compressed_size: u32,
    pub thumb_format: ObjectFormatCode,
    pub thumb_compressed_size: u32,
    pub thumb_pix_width: u32,
    pub thumb_pix_height: u32,
    pub image_pix_width: u32,
    pub image_pix_height: u32,
    pub image_bit_depth: u32,
    pub parent_object: u32,
    pub association_type: u16,
    pub association_desc: u32,
    pub sequence_number: u32,
    pub filename: String,
    pub capture_date: String,
    pub modification_date: String,
    pub keywords: String,
}

impl ObjectInfo {
    /// Parses a raw PTP `ObjectInfo` payload (without the 12-byte Data container header).
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let mut cursor = Cursor::new(bytes);

        Ok(Self {
            storage_id: cursor.read_u32()?,
            object_format: ObjectFormatCode(cursor.read_u16()?),
            protection_status: cursor.read_u16()?,
            object_compressed_size: cursor.read_u32()?,
            thumb_format: ObjectFormatCode(cursor.read_u16()?),
            thumb_compressed_size: cursor.read_u32()?,
            thumb_pix_width: cursor.read_u32()?,
            thumb_pix_height: cursor.read_u32()?,
            image_pix_width: cursor.read_u32()?,
            image_pix_height: cursor.read_u32()?,
            image_bit_depth: cursor.read_u32()?,
            parent_object: cursor.read_u32()?,
            association_type: cursor.read_u16()?,
            association_desc: cursor.read_u32()?,
            sequence_number: cursor.read_u32()?,
            filename: cursor.read_ptp_string()?,
            capture_date: cursor.read_ptp_string()?,
            modification_date: cursor.read_ptp_string()?,
            keywords: cursor.read_ptp_string()?,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::cursor::{encode_ptp_string, encode_u16, encode_u32, encode_u32_array, encode_u64};

    #[test]
    fn parses_u32_array_payload() {
        let mut raw = Vec::new();
        encode_u32_array(&[0x0001_0001, 0x0002_0001], &mut raw).unwrap();
        assert_eq!(
            parse_u32_array(&raw).unwrap().as_ref(),
            &[0x0001_0001, 0x0002_0001]
        );
    }

    #[test]
    fn parses_storage_info_dataset() {
        let mut raw = Vec::new();
        encode_u16(0x0004, &mut raw); // RemovableRAM
        encode_u16(0x0002, &mut raw); // GenericHierarchical
        encode_u16(0x0000, &mut raw); // ReadWrite
        encode_u64(128_000_000_000, &mut raw);
        encode_u64(64_000_000_000, &mut raw);
        encode_u32(1200, &mut raw);
        encode_ptp_string("XQD Slot 1", &mut raw).unwrap();
        encode_ptp_string("NIKON D850", &mut raw).unwrap();

        let info = StorageInfo::parse(&raw).unwrap();
        assert_eq!(info.storage_type, 0x0004);
        assert_eq!(info.filesystem_type, 0x0002);
        assert_eq!(info.access_capability, 0x0000);
        assert_eq!(info.max_capacity, 128_000_000_000);
        assert_eq!(info.free_space_in_bytes, 64_000_000_000);
        assert_eq!(info.free_space_in_images, 1200);
        assert_eq!(info.storage_description, "XQD Slot 1");
        assert_eq!(info.volume_label, "NIKON D850");
    }

    #[test]
    fn parses_object_info_dataset() {
        let mut raw = Vec::new();
        encode_u32(0x0001_0001, &mut raw); // storage_id
        encode_u16(ObjectFormatCode::EXIF_JPEG.0, &mut raw);
        encode_u16(0, &mut raw); // protection_status
        encode_u32(12_345_678, &mut raw); // object_compressed_size
        encode_u16(ObjectFormatCode::EXIF_JPEG.0, &mut raw);
        encode_u32(16_384, &mut raw); // thumb_compressed_size
        encode_u32(160, &mut raw);
        encode_u32(120, &mut raw);
        encode_u32(8256, &mut raw);
        encode_u32(5504, &mut raw);
        encode_u32(24, &mut raw); // bit depth
        encode_u32(0x0000_0001, &mut raw); // parent_object
        encode_u16(0, &mut raw); // association_type
        encode_u32(0, &mut raw); // association_desc
        encode_u32(1, &mut raw); // sequence_number
        encode_ptp_string("DSC_0001.JPG", &mut raw).unwrap();
        encode_ptp_string("20261227T014943", &mut raw).unwrap();
        encode_ptp_string("20261227T014943", &mut raw).unwrap();
        encode_ptp_string("", &mut raw).unwrap();

        let info = ObjectInfo::parse(&raw).unwrap();
        assert_eq!(info.storage_id, 0x0001_0001);
        assert_eq!(info.object_format, ObjectFormatCode::EXIF_JPEG);
        assert_eq!(info.object_compressed_size, 12_345_678);
        assert_eq!(info.image_pix_width, 8256);
        assert_eq!(info.image_pix_height, 5504);
        assert_eq!(info.filename, "DSC_0001.JPG");
        assert_eq!(info.keywords, "");
    }

    #[test]
    fn parses_u16_array_dataset() {
        let mut raw = Vec::new();
        encode_u32(3, &mut raw);
        encode_u16(0xD05D, &mut raw);
        encode_u16(0xD061, &mut raw);
        encode_u16(0xD1AC, &mut raw);
        assert_eq!(parse_u16_array(&raw).unwrap().as_ref(), &[0xD05D, 0xD061, 0xD1AC]);
    }

    #[test]
    fn rejects_truncated_datasets() {
        assert_eq!(
            StorageInfo::parse(&[0u8; 4]).unwrap_err(),
            PtpError::UnexpectedEof
        );
        assert_eq!(
            ObjectInfo::parse(&[0u8; 10]).unwrap_err(),
            PtpError::UnexpectedEof
        );
    }
}
