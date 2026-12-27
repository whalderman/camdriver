//! ISO 15740 device property codes, dataset parsing, encoding, and formatting.

use core::fmt;
use core::str::FromStr;

use crate::codes::DevicePropCode;
use crate::cursor::{
    Cursor, encode_i8, encode_i8_array, encode_i16, encode_i16_array, encode_i32, encode_i32_array,
    encode_i64, encode_i128, encode_ptp_string, encode_u8, encode_u8_array, encode_u16,
    encode_u16_array, encode_u32, encode_u32_array, encode_u64, encode_u128,
};
use crate::error::PtpError;
use crate::nikon;

/// ISO 15740 PTP data type code (Table 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DataTypeCode(pub u16);

impl DataTypeCode {
    pub const UNDEF: Self = Self(0x0000);
    pub const INT8: Self = Self(0x0001);
    pub const UINT8: Self = Self(0x0002);
    pub const INT16: Self = Self(0x0003);
    pub const UINT16: Self = Self(0x0004);
    pub const INT32: Self = Self(0x0005);
    pub const UINT32: Self = Self(0x0006);
    pub const INT64: Self = Self(0x0007);
    pub const UINT64: Self = Self(0x0008);
    pub const INT128: Self = Self(0x0009);
    pub const UINT128: Self = Self(0x000A);
    pub const AINT8: Self = Self(0x4001);
    pub const AUINT8: Self = Self(0x4002);
    pub const AINT16: Self = Self(0x4003);
    pub const AUINT16: Self = Self(0x4004);
    pub const AINT32: Self = Self(0x4005);
    pub const AUINT32: Self = Self(0x4006);
    pub const STR: Self = Self(0xFFFF);

    /// Returns a human-readable name for the ISO 15740 data type code.
    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        match self.0 {
            0x0000 => Some("UNDEF"),
            0x0001 => Some("INT8"),
            0x0002 => Some("UINT8"),
            0x0003 => Some("INT16"),
            0x0004 => Some("UINT16"),
            0x0005 => Some("INT32"),
            0x0006 => Some("UINT32"),
            0x0007 => Some("INT64"),
            0x0008 => Some("UINT64"),
            0x0009 => Some("INT128"),
            0x000A => Some("UINT128"),
            0x4001 => Some("AINT8"),
            0x4002 => Some("AUINT8"),
            0x4003 => Some("AINT16"),
            0x4004 => Some("AUINT16"),
            0x4005 => Some("AINT32"),
            0x4006 => Some("AUINT32"),
            0xFFFF => Some("STR"),
            _ => None,
        }
    }
}

impl fmt::Display for DataTypeCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name} (0x{:04X})", self.0),
            None => write!(f, "0x{:04X}", self.0),
        }
    }
}

/// Typed value carried in PTP `DevicePropDesc`, `GetDevicePropValue`, and
/// `SetDevicePropValue` datasets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropValue {
    Int8(i8),
    UInt8(u8),
    Int16(i16),
    UInt16(u16),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Int128(i128),
    UInt128(u128),
    AInt8(Box<[i8]>),
    AUInt8(Box<[u8]>),
    AInt16(Box<[i16]>),
    AUInt16(Box<[u16]>),
    AInt32(Box<[i32]>),
    AUInt32(Box<[u32]>),
    Str(Box<str>),
}

impl PropValue {
    /// Returns the corresponding ISO 15740 `DataTypeCode` for this value.
    #[must_use]
    pub const fn data_type(&self) -> DataTypeCode {
        match self {
            Self::Int8(_) => DataTypeCode::INT8,
            Self::UInt8(_) => DataTypeCode::UINT8,
            Self::Int16(_) => DataTypeCode::INT16,
            Self::UInt16(_) => DataTypeCode::UINT16,
            Self::Int32(_) => DataTypeCode::INT32,
            Self::UInt32(_) => DataTypeCode::UINT32,
            Self::Int64(_) => DataTypeCode::INT64,
            Self::UInt64(_) => DataTypeCode::UINT64,
            Self::Int128(_) => DataTypeCode::INT128,
            Self::UInt128(_) => DataTypeCode::UINT128,
            Self::AInt8(_) => DataTypeCode::AINT8,
            Self::AUInt8(_) => DataTypeCode::AUINT8,
            Self::AInt16(_) => DataTypeCode::AINT16,
            Self::AUInt16(_) => DataTypeCode::AUINT16,
            Self::AInt32(_) => DataTypeCode::AINT32,
            Self::AUInt32(_) => DataTypeCode::AUINT32,
            Self::Str(_) => DataTypeCode::STR,
        }
    }

    /// Reads a `PropValue` of the given `data_type` from `cursor`.
    pub(crate) fn parse(
        data_type: DataTypeCode,
        cursor: &mut Cursor<'_>,
    ) -> Result<Self, PtpError> {
        match data_type {
            DataTypeCode::INT8 => Ok(Self::Int8(cursor.read_i8()?)),
            DataTypeCode::UINT8 => Ok(Self::UInt8(cursor.read_u8()?)),
            DataTypeCode::INT16 => Ok(Self::Int16(cursor.read_i16()?)),
            DataTypeCode::UINT16 => Ok(Self::UInt16(cursor.read_u16()?)),
            DataTypeCode::INT32 => Ok(Self::Int32(cursor.read_i32()?)),
            DataTypeCode::UINT32 => Ok(Self::UInt32(cursor.read_u32()?)),
            DataTypeCode::INT64 => Ok(Self::Int64(cursor.read_i64()?)),
            DataTypeCode::UINT64 => Ok(Self::UInt64(cursor.read_u64()?)),
            DataTypeCode::INT128 => Ok(Self::Int128(cursor.read_i128()?)),
            DataTypeCode::UINT128 => Ok(Self::UInt128(cursor.read_u128()?)),
            DataTypeCode::AINT8 => Ok(Self::AInt8(cursor.read_i8_array()?)),
            DataTypeCode::AUINT8 => Ok(Self::AUInt8(cursor.read_u8_array()?)),
            DataTypeCode::AINT16 => Ok(Self::AInt16(cursor.read_i16_array()?)),
            DataTypeCode::AUINT16 => Ok(Self::AUInt16(cursor.read_u16_array()?)),
            DataTypeCode::AINT32 => Ok(Self::AInt32(cursor.read_i32_array()?)),
            DataTypeCode::AUINT32 => Ok(Self::AUInt32(cursor.read_u32_array()?)),
            DataTypeCode::STR => Ok(Self::Str(cursor.read_ptp_string()?.into_boxed_str())),
            other => Err(PtpError::UnsupportedDataType(other.0)),
        }
    }

    /// Parses a raw `GetDevicePropValue` payload for the given `data_type`.
    pub fn parse_bytes(data_type: DataTypeCode, bytes: &[u8]) -> Result<Self, PtpError> {
        let mut cursor = Cursor::new(bytes);
        Self::parse(data_type, &mut cursor)
    }

    /// Appends the little-endian PTP wire encoding of this value onto `out`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), PtpError> {
        match self {
            Self::Int8(v) => encode_i8(*v, out),
            Self::UInt8(v) => encode_u8(*v, out),
            Self::Int16(v) => encode_i16(*v, out),
            Self::UInt16(v) => encode_u16(*v, out),
            Self::Int32(v) => encode_i32(*v, out),
            Self::UInt32(v) => encode_u32(*v, out),
            Self::Int64(v) => encode_i64(*v, out),
            Self::UInt64(v) => encode_u64(*v, out),
            Self::Int128(v) => encode_i128(*v, out),
            Self::UInt128(v) => encode_u128(*v, out),
            Self::AInt8(items) => encode_i8_array(items, out)?,
            Self::AUInt8(items) => encode_u8_array(items, out)?,
            Self::AInt16(items) => encode_i16_array(items, out)?,
            Self::AUInt16(items) => encode_u16_array(items, out)?,
            Self::AInt32(items) => encode_i32_array(items, out)?,
            Self::AUInt32(items) => encode_u32_array(items, out)?,
            Self::Str(s) => encode_ptp_string(s, out)?,
        }
        Ok(())
    }

    /// Parses a user-supplied string into a `PropValue` matching `data_type`.
    ///
    /// Integer fields accept decimal or `0x`-prefixed hexadecimal literals.
    /// Array fields accept comma-separated values (empty string yields an empty array).
    pub fn parse_str(data_type: DataTypeCode, input: &str) -> Result<Self, PtpError> {
        let trimmed = input.trim();
        match data_type {
            DataTypeCode::INT8 => Ok(Self::Int8(parse_int_signed(data_type, trimmed)?)),
            DataTypeCode::UINT8 => Ok(Self::UInt8(parse_int_unsigned(data_type, trimmed)?)),
            DataTypeCode::INT16 => Ok(Self::Int16(parse_int_signed(data_type, trimmed)?)),
            DataTypeCode::UINT16 => Ok(Self::UInt16(parse_int_unsigned(data_type, trimmed)?)),
            DataTypeCode::INT32 => Ok(Self::Int32(parse_int_signed(data_type, trimmed)?)),
            DataTypeCode::UINT32 => Ok(Self::UInt32(parse_int_unsigned(data_type, trimmed)?)),
            DataTypeCode::INT64 => Ok(Self::Int64(parse_int_signed(data_type, trimmed)?)),
            DataTypeCode::UINT64 => Ok(Self::UInt64(parse_int_unsigned(data_type, trimmed)?)),
            DataTypeCode::INT128 => Ok(Self::Int128(parse_int_signed(data_type, trimmed)?)),
            DataTypeCode::UINT128 => Ok(Self::UInt128(parse_int_unsigned(data_type, trimmed)?)),
            DataTypeCode::AINT8 => Ok(Self::AInt8(parse_list(data_type, trimmed, parse_int_signed)?)),
            DataTypeCode::AUINT8 => Ok(Self::AUInt8(parse_list(
                data_type,
                trimmed,
                parse_int_unsigned,
            )?)),
            DataTypeCode::AINT16 => Ok(Self::AInt16(parse_list(
                data_type,
                trimmed,
                parse_int_signed,
            )?)),
            DataTypeCode::AUINT16 => Ok(Self::AUInt16(parse_list(
                data_type,
                trimmed,
                parse_int_unsigned,
            )?)),
            DataTypeCode::AINT32 => Ok(Self::AInt32(parse_list(
                data_type,
                trimmed,
                parse_int_signed,
            )?)),
            DataTypeCode::AUINT32 => Ok(Self::AUInt32(parse_list(
                data_type,
                trimmed,
                parse_int_unsigned,
            )?)),
            DataTypeCode::STR => Ok(Self::Str(input.into())),
            other => Err(PtpError::UnsupportedDataType(other.0)),
        }
    }

    /// Converts an `i64` integer into a `PropValue` matching `data_type`.
    pub fn from_i64_for_type(data_type: DataTypeCode, value: i64) -> Result<Self, PtpError> {
        integer_value_from_i64(data_type, value)
    }

    /// Returns this value as a `u64` if it is a non-negative integer variant that fits.
    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Self::UInt8(v) => Some(u64::from(v)),
            Self::UInt16(v) => Some(u64::from(v)),
            Self::UInt32(v) => Some(u64::from(v)),
            Self::UInt64(v) => Some(v),
            Self::Int8(v) => u64::try_from(v).ok(),
            Self::Int16(v) => u64::try_from(v).ok(),
            Self::Int32(v) => u64::try_from(v).ok(),
            Self::Int64(v) => u64::try_from(v).ok(),
            Self::Int128(v) => u64::try_from(v).ok(),
            Self::UInt128(v) => u64::try_from(v).ok(),
            _ => None,
        }
    }

    /// Returns this value as an `i64` if it is an integer variant that fits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int8(v) => Some(i64::from(v)),
            Self::Int16(v) => Some(i64::from(v)),
            Self::Int32(v) => Some(i64::from(v)),
            Self::Int64(v) => Some(v),
            Self::UInt8(v) => Some(i64::from(v)),
            Self::UInt16(v) => Some(i64::from(v)),
            Self::UInt32(v) => Some(i64::from(v)),
            Self::UInt64(v) => i64::try_from(v).ok(),
            Self::Int128(v) => i64::try_from(v).ok(),
            Self::UInt128(v) => i64::try_from(v).ok(),
            _ => None,
        }
    }
}

fn parse_list<T>(
    data_type: DataTypeCode,
    input: &str,
    parse_elem: fn(DataTypeCode, &str) -> Result<T, PtpError>,
) -> Result<Box<[T]>, PtpError> {
    if input.is_empty() {
        return Ok(Box::new([]));
    }
    let mut out = Vec::new();
    for part in input.split(',') {
        out.push(parse_elem(data_type, part.trim())?);
    }
    Ok(out.into_boxed_slice())
}

fn parse_int_unsigned<T>(data_type: DataTypeCode, s: &str) -> Result<T, PtpError>
where
    T: TryFrom<u128>,
{
    let raw = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u128::from_str_radix(hex, 16)
    } else {
        u128::from_str(s)
    }
    .map_err(|_| PtpError::InvalidPropertyValue {
        data_type: data_type.0,
        reason: "invalid unsigned integer literal",
    })?;
    T::try_from(raw).map_err(|_| PtpError::InvalidPropertyValue {
        data_type: data_type.0,
        reason: "integer value out of range",
    })
}

fn parse_int_signed<T>(data_type: DataTypeCode, s: &str) -> Result<T, PtpError>
where
    T: TryFrom<i128>,
{
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let raw = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        let mag = i128::from_str_radix(hex, 16).map_err(|_| PtpError::InvalidPropertyValue {
            data_type: data_type.0,
            reason: "invalid signed hexadecimal literal",
        })?;
        if neg { -mag } else { mag }
    } else {
        i128::from_str(s).map_err(|_| PtpError::InvalidPropertyValue {
            data_type: data_type.0,
            reason: "invalid signed integer literal",
        })?
    };
    T::try_from(raw).map_err(|_| PtpError::InvalidPropertyValue {
        data_type: data_type.0,
        reason: "integer value out of range",
    })
}

impl fmt::Display for PropValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int8(v) => write!(f, "{v}"),
            Self::UInt8(v) => write!(f, "{v}"),
            Self::Int16(v) => write!(f, "{v}"),
            Self::UInt16(v) => write!(f, "{v}"),
            Self::Int32(v) => write!(f, "{v}"),
            Self::UInt32(v) => write!(f, "{v}"),
            Self::Int64(v) => write!(f, "{v}"),
            Self::UInt64(v) => write!(f, "{v}"),
            Self::Int128(v) => write!(f, "{v}"),
            Self::UInt128(v) => write!(f, "{v}"),
            Self::AInt8(items) => fmt_slice(f, items),
            Self::AUInt8(items) => fmt_slice(f, items),
            Self::AInt16(items) => fmt_slice(f, items),
            Self::AUInt16(items) => fmt_slice(f, items),
            Self::AInt32(items) => fmt_slice(f, items),
            Self::AUInt32(items) => fmt_slice(f, items),
            Self::Str(s) => f.write_str(s),
        }
    }
}

fn fmt_slice<T: fmt::Display>(f: &mut fmt::Formatter<'_>, items: &[T]) -> fmt::Result {
    f.write_str("[")?;
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    f.write_str("]")
}

/// Property mutability reported in `DevicePropDesc::GetSet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PropAccess {
    ReadOnly = 0x00,
    ReadWrite = 0x01,
}

impl TryFrom<u8> for PropAccess {
    type Error = PtpError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x00 => Ok(Self::ReadOnly),
            0x01 => Ok(Self::ReadWrite),
            other => Err(PtpError::InvalidAccessMode(other)),
        }
    }
}

/// Allowed-value constraint carried in `DevicePropDesc::FORM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropForm {
    None,
    Range {
        min: PropValue,
        max: PropValue,
        step: PropValue,
    },
    Enum(Box<[PropValue]>),
}

/// Decoded ISO 15740 `DevicePropDesc` dataset returned by `GetDevicePropDesc` (`0x1014`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePropDesc {
    pub code: DevicePropCode,
    pub data_type: DataTypeCode,
    pub access: PropAccess,
    pub default_value: PropValue,
    pub current_value: PropValue,
    pub form: PropForm,
}

impl DevicePropDesc {
    /// Parses a raw PTP `DevicePropDesc` payload (without the 12-byte Data container header).
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let mut cursor = Cursor::new(bytes);

        let code = DevicePropCode(cursor.read_u16()?);
        let data_type = DataTypeCode(cursor.read_u16()?);
        let access = PropAccess::try_from(cursor.read_u8()?)?;
        let default_value = PropValue::parse(data_type, &mut cursor)?;
        let current_value = PropValue::parse(data_type, &mut cursor)?;
        let form_flag = cursor.read_u8()?;

        let form = match form_flag {
            0x00 => PropForm::None,
            0x01 => {
                let min = PropValue::parse(data_type, &mut cursor)?;
                let max = PropValue::parse(data_type, &mut cursor)?;
                let step = PropValue::parse(data_type, &mut cursor)?;
                PropForm::Range { min, max, step }
            }
            0x02 => {
                let count = usize::from(cursor.read_u16()?);
                let mut values = Vec::with_capacity(count.min(cursor.remaining()));
                for _ in 0..count {
                    values.push(PropValue::parse(data_type, &mut cursor)?);
                }
                PropForm::Enum(values.into_boxed_slice())
            }
            other => return Err(PtpError::InvalidFormFlag(other)),
        };

        Ok(Self {
            code,
            data_type,
            access,
            default_value,
            current_value,
            form,
        })
    }

    /// Coerces and validates a requested property write against this descriptor's
    /// access mode, wire data type, hardware-switch writability, and form constraint.
    ///
    /// For [`PropForm::Range`], integer values are clamped into `min..=max` and
    /// snapped to the nearest legal `min + k * step` value before converting back
    /// to `self.data_type`.
    pub fn coerce_and_validate_write(&self, requested: &PropValue) -> Result<PropValue, PtpError> {
        if self.access != PropAccess::ReadWrite {
            return Err(PtpError::InvalidAccessMode(self.access as u8));
        }

        let coerced = if let Some(int_val) = requested.as_i64() {
            PropValue::from_i64_for_type(self.data_type, int_val)?
        } else if requested.data_type() == self.data_type {
            requested.clone()
        } else {
            return Err(PtpError::InvalidPropertyValue {
                data_type: self.data_type.0,
                reason: "property value data type does not match descriptor",
            });
        };

        if !is_prop_value_writable(self.code, &coerced) {
            return Err(PtpError::InvalidPropertyValue {
                data_type: self.data_type.0,
                reason: "value reflects a physical hardware switch and cannot be set via software",
            });
        }

        match &self.form {
            PropForm::None => Ok(coerced),
            PropForm::Enum(items) => {
                if items.contains(&coerced) {
                    Ok(coerced)
                } else {
                    Err(PtpError::InvalidPropertyValue {
                        data_type: self.data_type.0,
                        reason: "value is not listed in the property's allowed enum values",
                    })
                }
            }
            PropForm::Range { min, max, step } => {
                let (Some(lo), Some(hi), Some(stride), Some(val)) = (
                    min.as_i64(),
                    max.as_i64(),
                    step.as_i64(),
                    coerced.as_i64(),
                ) else {
                    return Err(PtpError::InvalidPropertyValue {
                        data_type: self.data_type.0,
                        reason: "range constraint is not an integer",
                    });
                };
                if hi < lo || stride <= 0 {
                    return Err(PtpError::InvalidPropertyValue {
                        data_type: self.data_type.0,
                        reason: "invalid property range descriptor",
                    });
                }

                let clamped = val.clamp(lo, hi);
                let lo_wide = i128::from(lo);
                let hi_wide = i128::from(hi);
                let stride_wide = i128::from(stride);
                let offset = i128::from(clamped) - lo_wide;
                let rem = offset % stride_wide;
                let floored = lo_wide + (offset - rem);
                let snapped_wide = if rem.saturating_mul(2) >= stride_wide {
                    let rounded_up = floored + stride_wide;
                    if rounded_up <= hi_wide {
                        rounded_up
                    } else {
                        floored
                    }
                } else {
                    floored
                };
                let snapped_i64 =
                    i64::try_from(snapped_wide).map_err(|_| PtpError::InvalidPropertyValue {
                        data_type: self.data_type.0,
                        reason: "snapped range value out of bounds",
                    })?;
                let snapped_val = PropValue::from_i64_for_type(self.data_type, snapped_i64)?;
                if !is_prop_value_writable(self.code, &snapped_val) {
                    return Err(PtpError::InvalidPropertyValue {
                        data_type: self.data_type.0,
                        reason: "value reflects a physical hardware switch and cannot be set via software",
                    });
                }
                Ok(snapped_val)
            }
        }
    }
}

/// Formats a property value in human-readable camera units when known.
#[must_use]
pub fn format_prop_value(code: DevicePropCode, val: &PropValue) -> String {
    if let Some(u) = val.as_u64()
        && let Some(label) = format_enum_prop_value(code, u)
    {
        return label.to_owned();
    }

    match code {
        DevicePropCode::F_NUMBER => {
            if let Some(v) = val.as_u64() {
                let whole = v / 100;
                let rem = v % 100;
                return if rem % 10 == 0 {
                    format!("f/{whole}.{}", rem / 10)
                } else {
                    format!("f/{whole}.{rem:02}")
                };
            }
        }
        DevicePropCode::EXPOSURE_TIME => {
            if let Some(v) = val.as_u64() {
                return format_exposure_time_100us(v);
            }
        }
        nikon::SHUTTER_SPEED => {
            if let Some(v) = val.as_u64() {
                return format_nikon_shutter_speed(v);
            }
        }
        DevicePropCode::EXPOSURE_INDEX => {
            if let Some(v) = val.as_u64() {
                return format!("ISO {v}");
            }
        }
        DevicePropCode::EXPOSURE_BIAS_COMPENSATION => {
            if let Some(v) = val.as_i64() {
                return format_exposure_bias_milliev(v);
            }
        }
        DevicePropCode::BATTERY_LEVEL => {
            if let Some(v) = val.as_u64() {
                return format!("{v}%");
            }
        }
        DevicePropCode::FOCAL_LENGTH => {
            if let Some(v) = val.as_u64() {
                let whole = v / 100;
                let tenth = (v % 100) / 10;
                return format!("{whole}.{tenth} mm");
            }
        }
        nikon::WB_COLOR_TEMP => {
            if let Some(v) = val.as_u64() {
                return format!("{v} K");
            }
        }
        nikon::ACTIVE_PIC_CTRL_ITEM => {
            if let Some(v) = val.as_u64() {
                if (101..=109).contains(&v) {
                    return format!("Option P-{}", v - 100);
                }
                if (201..=209).contains(&v) {
                    return format!("Custom C-{}", v - 200);
                }
            }
        }
        _ => {}
    }

    val.to_string()
}

fn format_enum_prop_value(code: DevicePropCode, v: u64) -> Option<&'static str> {
    match code {
        DevicePropCode::WHITE_BALANCE => white_balance_name(v),
        DevicePropCode::EXPOSURE_PROGRAM_MODE => exposure_program_name(v),
        DevicePropCode::FOCUS_MODE => focus_mode_name(v),
        DevicePropCode::EXPOSURE_METERING_MODE => metering_mode_name(v),
        DevicePropCode::FLASH_MODE => flash_mode_name(v),
        DevicePropCode::STILL_CAPTURE_MODE => still_capture_mode_name(v),
        nikon::LIVE_VIEW_IMAGE_SIZE => match u8::try_from(v).ok().and_then(|n| nikon::LiveViewSize::try_from(n).ok()) {
            Some(nikon::LiveViewSize::Qvga) => Some("QVGA (320×240)"),
            Some(nikon::LiveViewSize::Vga) => Some("VGA (640×480)"),
            Some(nikon::LiveViewSize::Xga) => Some("XGA (1024×768)"),
            None => None,
        },
        nikon::LIVE_VIEW_STATUS | nikon::ISO_AUTO => match v {
            0 => Some("Off"),
            1 => Some("On"),
            _ => None,
        },
        nikon::RECORDING_MEDIA => match v {
            0 => Some("Card"),
            1 => Some("SDRAM"),
            2 => Some("Card+SDRAM"),
            _ => None,
        },
        nikon::ACTIVE_PIC_CTRL_ITEM => nikon_pic_ctrl_item_name(v),
        nikon::LIVE_VIEW_AF_FOCUS => nikon_lv_af_focus_name(v),
        nikon::LIVE_VIEW_AF_AREA => nikon_lv_af_area_name(v),
        nikon::AUTOFOCUS_MODE => nikon_autofocus_mode_name(v),
        nikon::LIVE_VIEW_SELECTOR => match v {
            0 => Some("Still"),
            1 => Some("Movie"),
            _ => None,
        },
        _ => None,
    }
}

fn format_exposure_time_100us(v: u64) -> String {
    if v == 0 {
        return "0 s".to_owned();
    }
    if v >= 10_000 {
        let tenths = (v.saturating_add(500)) / 1_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        return format!("{whole}.{frac} s");
    }
    let denom = (10_000u64.saturating_add(v / 2)) / v;
    format!("1/{denom} s")
}

fn format_nikon_shutter_speed(v: u64) -> String {
    match v {
        0xFFFF_FFFF => "Bulb".to_owned(),
        0xFFFF_FFFE => "Time".to_owned(),
        raw => {
            let num = (raw >> 16) & 0xFFFF;
            let den = raw & 0xFFFF;
            if den == 0 {
                format!("{raw}")
            } else if den == 1 {
                format!("{num} s")
            } else {
                format!("{num}/{den} s")
            }
        }
    }
}

fn format_exposure_bias_milliev(v: i64) -> String {
    let tenths_mag = (v.unsigned_abs().saturating_add(50)) / 100;
    let whole = tenths_mag / 10;
    let frac = tenths_mag % 10;
    if tenths_mag == 0 {
        "0.0 EV".to_owned()
    } else if v < 0 {
        format!("-{whole}.{frac} EV")
    } else {
        format!("+{whole}.{frac} EV")
    }
}

const fn white_balance_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("Manual"),
        0x0002 => Some("Auto"),
        0x0003 => Some("One-push Auto"),
        0x0004 => Some("Daylight"),
        0x0005 => Some("Fluorescent"),
        0x0006 => Some("Incandescent"),
        0x0007 => Some("Flash"),
        0x8010 => Some("Cloudy"),
        0x8011 => Some("Shade"),
        0x8012 => Some("Color Temp"),
        0x8013 => Some("Preset Manual"),
        _ => None,
    }
}

const fn exposure_program_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("M"),
        0x0002 => Some("P"),
        0x0003 => Some("A"),
        0x0004 => Some("S"),
        0x8010 => Some("Auto"),
        0x8016 => Some("Auto (No Flash)"),
        _ => None,
    }
}

const fn focus_mode_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("MF"),
        0x0002 => Some("AF"),
        0x0003 => Some("AF Macro"),
        0x8010 => Some("AF-S"),
        0x8011 => Some("AF-C"),
        0x8012 => Some("AF-A"),
        0x8013 => Some("MF (Fixed)"),
        _ => None,
    }
}

const fn metering_mode_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("Average"),
        0x0002 => Some("Center-weighted"),
        0x0003 => Some("Matrix"),
        0x0004 => Some("Spot"),
        0x8010 => Some("Highlight-weighted"),
        _ => None,
    }
}

const fn flash_mode_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("Auto"),
        0x0002 => Some("Off"),
        0x0003 => Some("Fill"),
        0x0004 => Some("Red-eye Auto"),
        0x0005 => Some("Red-eye Fill"),
        0x0006 => Some("External Sync"),
        _ => None,
    }
}

const fn still_capture_mode_name(v: u64) -> Option<&'static str> {
    match v {
        0x0001 => Some("Single (S)"),
        0x0002 => Some("Burst (C)"),
        0x0003 => Some("Timelapse"),
        0x8010 => Some("CL"),
        0x8011 => Some("CH"),
        0x8012 => Some("Self-timer"),
        0x8013 => Some("Mup"),
        0x8016 => Some("Quiet (Q)"),
        0x8018 => Some("Quiet Continuous (Qc)"),
        _ => None,
    }
}

const fn nikon_lv_af_focus_name(v: u64) -> Option<&'static str> {
    match v {
        0 => Some("AF-S"),
        1 | 2 => Some("AF-F"),
        3 => Some("MF (Fixed)"),
        4 => Some("MF"),
        _ => None,
    }
}

const fn nikon_pic_ctrl_item_name(v: u64) -> Option<&'static str> {
    match v {
        1 => Some("Standard"),
        2 => Some("Neutral"),
        3 => Some("Vivid"),
        4 => Some("Monochrome"),
        5 => Some("Portrait"),
        6 => Some("Landscape"),
        7 => Some("Flat"),
        8 => Some("Auto"),
        _ => None,
    }
}

const fn nikon_lv_af_area_name(v: u64) -> Option<&'static str> {
    match v {
        0 => Some("Face-priority"),
        1 => Some("Wide-area"),
        2 => Some("Normal-area"),
        3 => Some("Subject-tracking"),
        4 => Some("Pinpoint"),
        _ => None,
    }
}

const fn nikon_autofocus_mode_name(v: u64) -> Option<&'static str> {
    match v {
        0 => Some("AF-S"),
        1 => Some("AF-C"),
        2 => Some("AF-A"),
        3 => Some("MF (Fixed)"),
        4 => Some("MF"),
        _ => None,
    }
}

/// Returns `false` for vendor enum values that strictly mirror a physical
/// hardware switch state and cannot be written over PTP (for example Nikon's
/// `MF (Fixed)` value on `0xD061`, `0xD161`, and `0x500A`).
#[must_use]
pub const fn is_prop_value_writable(code: DevicePropCode, val: &PropValue) -> bool {
    !matches!(
        (code, val),
        (
            nikon::LIVE_VIEW_AF_FOCUS | nikon::AUTOFOCUS_MODE,
            PropValue::UInt8(3)
        ) | (DevicePropCode::FOCUS_MODE, PropValue::UInt16(0x8013))
    )
}

/// Parses a human-friendly label (e.g. `"af-f"`, `"face-priority"`, `"ISO 400"`,
/// `"f/2.8"`) against the descriptor's allowed enum or small discrete range values,
/// falling back to [`PropValue::parse_str`] for raw numeric/string literals.
pub fn parse_prop_value_for_desc(desc: &DevicePropDesc, input: &str) -> Result<PropValue, PtpError> {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();

    match &desc.form {
        PropForm::Enum(items) => {
            if let Some(matched) = find_named_value(desc.code, items.iter().cloned(), &lower) {
                return validate_writable_named_value(desc, matched);
            }
        }
        PropForm::Range { min, max, step } => {
            let discrete = expand_discrete_range(desc.data_type, min, max, step, 64);
            if let Some(matched) = find_named_value(desc.code, discrete.into_iter(), &lower) {
                return validate_writable_named_value(desc, matched);
            }
        }
        PropForm::None => {}
    }

    PropValue::parse_str(desc.data_type, trimmed)
}

fn validate_writable_named_value(
    desc: &DevicePropDesc,
    value: PropValue,
) -> Result<PropValue, PtpError> {
    if is_prop_value_writable(desc.code, &value) {
        Ok(value)
    } else {
        Err(PtpError::InvalidPropertyValue {
            data_type: desc.data_type.0,
            reason: "MF (Fixed) reflects the physical lens/body AF/M switch and cannot be set via software",
        })
    }
}

fn find_named_value(
    code: DevicePropCode,
    candidates: impl Iterator<Item = PropValue>,
    query_lower: &str,
) -> Option<PropValue> {
    let mut prefix_match = None;
    for candidate in candidates {
        let label = format_prop_value(code, &candidate).to_ascii_lowercase();
        if label == query_lower {
            return Some(candidate);
        }
        if !is_prop_value_writable(code, &candidate) {
            continue;
        }
        if prefix_match.is_none()
            && !query_lower.is_empty()
            && (label.starts_with(query_lower)
                || label
                    .split(|ch: char| ch.is_whitespace() || ch == '-')
                    .next()
                    == Some(query_lower))
        {
            prefix_match = Some(candidate);
        }
    }
    prefix_match
}

fn expand_discrete_range(
    data_type: DataTypeCode,
    min: &PropValue,
    max: &PropValue,
    step: &PropValue,
    max_steps: usize,
) -> Vec<PropValue> {
    let (Some(start), Some(end), Some(stride)) = (min.as_i64(), max.as_i64(), step.as_i64()) else {
        return Vec::new();
    };
    if stride <= 0 || end < start {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = start;
    while cur <= end && out.len() < max_steps {
        if let Ok(val) = integer_value_from_i64(data_type, cur) {
            out.push(val);
        } else {
            return Vec::new();
        }
        let Some(next) = cur.checked_add(stride) else {
            break;
        };
        cur = next;
    }
    out
}

fn integer_value_from_i64(data_type: DataTypeCode, value: i64) -> Result<PropValue, PtpError> {
    match data_type {
        DataTypeCode::INT8 => i8::try_from(value).map(PropValue::Int8),
        DataTypeCode::UINT8 => u8::try_from(value).map(PropValue::UInt8),
        DataTypeCode::INT16 => i16::try_from(value).map(PropValue::Int16),
        DataTypeCode::UINT16 => u16::try_from(value).map(PropValue::UInt16),
        DataTypeCode::INT32 => i32::try_from(value).map(PropValue::Int32),
        DataTypeCode::UINT32 => u32::try_from(value).map(PropValue::UInt32),
        DataTypeCode::INT64 => Ok(PropValue::Int64(value)),
        DataTypeCode::UINT64 => u64::try_from(value).map(PropValue::UInt64),
        _ => return Err(PtpError::UnsupportedDataType(data_type.0)),
    }
    .map_err(|_| PtpError::InvalidPropertyValue {
        data_type: data_type.0,
        reason: "range value out of bounds",
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_all_prop_value_variants() {
        let cases = [
            PropValue::Int8(-12),
            PropValue::UInt8(85),
            PropValue::Int16(-333),
            PropValue::UInt16(800),
            PropValue::Int32(-100_000),
            PropValue::UInt32(0x0001_00FA),
            PropValue::Int64(-9_876_543_210),
            PropValue::UInt64(9_876_543_210),
            PropValue::Int128(-123_456_789_012_345_678),
            PropValue::UInt128(123_456_789_012_345_678),
            PropValue::AInt8(Box::new([-1, 0, 1])),
            PropValue::AUInt8(Box::new([1, 2, 3])),
            PropValue::AInt16(Box::new([-500, 500])),
            PropValue::AUInt16(Box::new([100, 200, 400])),
            PropValue::AInt32(Box::new([-10, 10])),
            PropValue::AUInt32(Box::new([1, 2, 3])),
            PropValue::Str("Nikon D850".into()),
        ];

        let mut buf = Vec::new();
        for case in &cases {
            buf.clear();
            case.encode(&mut buf).unwrap();
            let decoded = PropValue::parse_bytes(case.data_type(), &buf).unwrap();
            assert_eq!(&decoded, case);
        }
    }

    #[test]
    fn parses_str_decimal_hex_and_arrays() {
        assert_eq!(
            PropValue::parse_str(DataTypeCode::UINT16, "800").unwrap(),
            PropValue::UInt16(800)
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::UINT16, "0x0320").unwrap(),
            PropValue::UInt16(800)
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::INT16, "-333").unwrap(),
            PropValue::Int16(-333)
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::INT16, "-0x14D").unwrap(),
            PropValue::Int16(-333)
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::AUINT16, "100, 200, 0x0190").unwrap(),
            PropValue::AUInt16(Box::new([100, 200, 400]))
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::AUINT32, "").unwrap(),
            PropValue::AUInt32(Box::new([]))
        );
        assert_eq!(
            PropValue::parse_str(DataTypeCode::STR, "20261227T014943").unwrap(),
            PropValue::Str("20261227T014943".into())
        );
        assert!(PropValue::parse_str(DataTypeCode::UINT8, "300").is_err());
        assert!(PropValue::parse_str(DataTypeCode::UNDEF, "1").is_err());
    }

    #[test]
    fn parses_device_prop_desc_none_range_and_enum() {
        // Range form (ExposureBiasCompensation)
        let mut raw = Vec::new();
        encode_u16(DevicePropCode::EXPOSURE_BIAS_COMPENSATION.0, &mut raw);
        encode_u16(DataTypeCode::INT16.0, &mut raw);
        encode_u8(PropAccess::ReadWrite as u8, &mut raw);
        encode_i16(0, &mut raw); // default
        encode_i16(-333, &mut raw); // current
        encode_u8(0x01, &mut raw); // Range
        encode_i16(-5000, &mut raw);
        encode_i16(5000, &mut raw);
        encode_i16(333, &mut raw);

        let desc = DevicePropDesc::parse(&raw).unwrap();
        assert_eq!(desc.code, DevicePropCode::EXPOSURE_BIAS_COMPENSATION);
        assert_eq!(desc.data_type, DataTypeCode::INT16);
        assert_eq!(desc.access, PropAccess::ReadWrite);
        assert_eq!(desc.default_value, PropValue::Int16(0));
        assert_eq!(desc.current_value, PropValue::Int16(-333));
        assert_eq!(
            desc.form,
            PropForm::Range {
                min: PropValue::Int16(-5000),
                max: PropValue::Int16(5000),
                step: PropValue::Int16(333),
            }
        );

        // Enum form (ExposureIndex)
        let mut raw_enum = Vec::new();
        encode_u16(DevicePropCode::EXPOSURE_INDEX.0, &mut raw_enum);
        encode_u16(DataTypeCode::UINT16.0, &mut raw_enum);
        encode_u8(PropAccess::ReadWrite as u8, &mut raw_enum);
        encode_u16(100, &mut raw_enum);
        encode_u16(800, &mut raw_enum);
        encode_u8(0x02, &mut raw_enum); // Enum
        encode_u16(3, &mut raw_enum);
        encode_u16(64, &mut raw_enum);
        encode_u16(100, &mut raw_enum);
        encode_u16(800, &mut raw_enum);

        let desc = DevicePropDesc::parse(&raw_enum).unwrap();
        assert_eq!(
            desc.form,
            PropForm::Enum(Box::new([
                PropValue::UInt16(64),
                PropValue::UInt16(100),
                PropValue::UInt16(800),
            ]))
        );

        // None form (BatteryLevel)
        let mut raw_none = Vec::new();
        encode_u16(DevicePropCode::BATTERY_LEVEL.0, &mut raw_none);
        encode_u16(DataTypeCode::UINT8.0, &mut raw_none);
        encode_u8(PropAccess::ReadOnly as u8, &mut raw_none);
        encode_u8(100, &mut raw_none);
        encode_u8(85, &mut raw_none);
        encode_u8(0x00, &mut raw_none);

        let desc = DevicePropDesc::parse(&raw_none).unwrap();
        assert_eq!(desc.access, PropAccess::ReadOnly);
        assert_eq!(desc.form, PropForm::None);
    }

    #[test]
    fn formats_known_camera_property_values() {
        assert_eq!(
            format_prop_value(DevicePropCode::F_NUMBER, &PropValue::UInt16(280)),
            "f/2.8"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::F_NUMBER, &PropValue::UInt16(800)),
            "f/8.0"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::F_NUMBER, &PropValue::UInt16(145)),
            "f/1.45"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::EXPOSURE_TIME, &PropValue::UInt32(40)),
            "1/250 s"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::EXPOSURE_TIME, &PropValue::UInt32(10_000)),
            "1.0 s"
        );
        assert_eq!(
            format_prop_value(nikon::SHUTTER_SPEED, &PropValue::UInt32(0x0001_00FA)),
            "1/250 s"
        );
        assert_eq!(
            format_prop_value(nikon::SHUTTER_SPEED, &PropValue::UInt32(0xFFFF_FFFF)),
            "Bulb"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::EXPOSURE_INDEX, &PropValue::UInt16(800)),
            "ISO 800"
        );
        assert_eq!(
            format_prop_value(
                DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
                &PropValue::Int16(-333)
            ),
            "-0.3 EV"
        );
        assert_eq!(
            format_prop_value(
                DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
                &PropValue::Int16(0)
            ),
            "0.0 EV"
        );
        assert_eq!(
            format_prop_value(
                DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
                &PropValue::Int16(667)
            ),
            "+0.7 EV"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::BATTERY_LEVEL, &PropValue::UInt8(85)),
            "85%"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::WHITE_BALANCE, &PropValue::UInt16(4)),
            "Daylight"
        );
        assert_eq!(
            format_prop_value(
                DevicePropCode::EXPOSURE_PROGRAM_MODE,
                &PropValue::UInt16(1)
            ),
            "M"
        );
        assert_eq!(
            format_prop_value(DevicePropCode::FOCUS_MODE, &PropValue::UInt16(0x8010)),
            "AF-S"
        );
        assert_eq!(
            format_prop_value(nikon::LIVE_VIEW_IMAGE_SIZE, &PropValue::UInt8(3)),
            "XGA (1024×768)"
        );
        assert_eq!(
            format_prop_value(nikon::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(0)),
            "AF-S"
        );
        assert_eq!(
            format_prop_value(nikon::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(2)),
            "AF-F"
        );
        assert_eq!(
            format_prop_value(nikon::LIVE_VIEW_AF_AREA, &PropValue::UInt8(0)),
            "Face-priority"
        );
    }

    #[test]
    fn formats_d850_wb_temp_iso_auto_and_pic_ctrl() {
        assert_eq!(
            format_prop_value(nikon::ISO_AUTO, &PropValue::UInt8(0)),
            "Off"
        );
        assert_eq!(
            format_prop_value(nikon::ISO_AUTO, &PropValue::UInt8(1)),
            "On"
        );
        assert_eq!(
            format_prop_value(nikon::WB_COLOR_TEMP, &PropValue::UInt16(5000)),
            "5000 K"
        );
        for (id, expected) in [
            (1u16, "Standard"),
            (2, "Neutral"),
            (3, "Vivid"),
            (4, "Monochrome"),
            (5, "Portrait"),
            (6, "Landscape"),
            (7, "Flat"),
            (8, "Auto"),
            (103, "Option P-3"),
            (209, "Custom C-9"),
        ] {
            assert_eq!(
                format_prop_value(nikon::ACTIVE_PIC_CTRL_ITEM, &PropValue::UInt16(id)),
                expected
            );
        }
    }

    #[test]
    fn coerces_and_validates_d850_range_writes() {
        let wb_temp = DevicePropDesc {
            code: nikon::WB_COLOR_TEMP,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(5000),
            current_value: PropValue::UInt16(5000),
            form: PropForm::Range {
                min: PropValue::UInt16(2500),
                max: PropValue::UInt16(10000),
                step: PropValue::UInt16(10),
            },
        };
        assert_eq!(
            wb_temp
                .coerce_and_validate_write(&PropValue::UInt32(5004))
                .unwrap(),
            PropValue::UInt16(5000)
        );
        assert_eq!(
            wb_temp
                .coerce_and_validate_write(&PropValue::UInt16(5005))
                .unwrap(),
            PropValue::UInt16(5010)
        );
        assert_eq!(
            wb_temp
                .coerce_and_validate_write(&PropValue::UInt16(1000))
                .unwrap(),
            PropValue::UInt16(2500)
        );
        assert_eq!(
            wb_temp
                .coerce_and_validate_write(&PropValue::UInt16(15000))
                .unwrap(),
            PropValue::UInt16(10000)
        );
        assert!(matches!(
            wb_temp.coerce_and_validate_write(&PropValue::Int16(-10)),
            Err(PtpError::InvalidPropertyValue { .. })
        ));
        assert!(matches!(
            wb_temp.coerce_and_validate_write(&PropValue::Str("5000".into())),
            Err(PtpError::InvalidPropertyValue { .. })
        ));

        let uneven_range = DevicePropDesc {
            code: DevicePropCode(0x5010),
            data_type: DataTypeCode::INT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::Int16(0),
            current_value: PropValue::Int16(0),
            form: PropForm::Range {
                min: PropValue::Int16(0),
                max: PropValue::Int16(10),
                step: PropValue::Int16(4),
            },
        };
        assert_eq!(
            uneven_range
                .coerce_and_validate_write(&PropValue::Int16(10))
                .unwrap(),
            PropValue::Int16(8)
        );
        assert_eq!(
            PropValue::from_i64_for_type(DataTypeCode::INT16, -333).unwrap(),
            PropValue::Int16(-333)
        );
        assert!(PropValue::from_i64_for_type(DataTypeCode::UINT8, -1).is_err());
    }

    #[test]
    fn coerces_and_validates_d850_enum_and_access_writes() {
        let iso_auto = DevicePropDesc {
            code: nikon::ISO_AUTO,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Range {
                min: PropValue::UInt8(0),
                max: PropValue::UInt8(1),
                step: PropValue::UInt8(1),
            },
        };
        assert_eq!(
            iso_auto
                .coerce_and_validate_write(&PropValue::UInt16(1))
                .unwrap(),
            PropValue::UInt8(1)
        );
        assert_eq!(
            iso_auto
                .coerce_and_validate_write(&PropValue::UInt8(5))
                .unwrap(),
            PropValue::UInt8(1)
        );

        let mut items: Vec<PropValue> = (1u16..=8).map(PropValue::UInt16).collect();
        items.extend((201u16..=209).map(PropValue::UInt16));
        let pic_ctrl = DevicePropDesc {
            code: nikon::ACTIVE_PIC_CTRL_ITEM,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(8),
            current_value: PropValue::UInt16(8),
            form: PropForm::Enum(items.into_boxed_slice()),
        };
        assert_eq!(
            pic_ctrl
                .coerce_and_validate_write(&PropValue::UInt8(7))
                .unwrap(),
            PropValue::UInt16(7)
        );
        assert_eq!(
            pic_ctrl
                .coerce_and_validate_write(&PropValue::UInt16(205))
                .unwrap(),
            PropValue::UInt16(205)
        );
        assert!(matches!(
            pic_ctrl.coerce_and_validate_write(&PropValue::UInt16(99)),
            Err(PtpError::InvalidPropertyValue { .. })
        ));

        let ro = DevicePropDesc {
            access: PropAccess::ReadOnly,
            ..iso_auto
        };
        assert_eq!(
            ro.coerce_and_validate_write(&PropValue::UInt8(1)),
            Err(PtpError::InvalidAccessMode(0))
        );

        let lv_af = DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
                PropValue::UInt8(4),
            ])),
        };
        assert!(matches!(
            lv_af.coerce_and_validate_write(&PropValue::UInt16(3)),
            Err(PtpError::InvalidPropertyValue { .. })
        ));
    }

    #[test]
    fn parses_named_prop_values_against_desc() {
        let lv_af_desc = DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
                PropValue::UInt8(4),
            ])),
        };
        assert_eq!(
            parse_prop_value_for_desc(&lv_af_desc, "af-f").unwrap(),
            PropValue::UInt8(2)
        );
        assert_eq!(
            parse_prop_value_for_desc(&lv_af_desc, "0").unwrap(),
            PropValue::UInt8(0)
        );
        assert_eq!(
            parse_prop_value_for_desc(&lv_af_desc, "mf").unwrap(),
            PropValue::UInt8(4)
        );
        assert!(matches!(
            parse_prop_value_for_desc(&lv_af_desc, "MF (Fixed)"),
            Err(PtpError::InvalidPropertyValue { .. })
        ));

        let lv_af_without_m_sel = DevicePropDesc {
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
            ])),
            ..lv_af_desc.clone()
        };
        assert!(matches!(
            parse_prop_value_for_desc(&lv_af_without_m_sel, "mf"),
            Err(PtpError::InvalidPropertyValue { .. })
        ));

        assert!(!is_prop_value_writable(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(3)
        ));
        assert!(!is_prop_value_writable(
            nikon::AUTOFOCUS_MODE,
            &PropValue::UInt8(3)
        ));
        assert!(!is_prop_value_writable(
            DevicePropCode::FOCUS_MODE,
            &PropValue::UInt16(0x8013)
        ));
        assert!(is_prop_value_writable(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(0)
        ));
        assert!(is_prop_value_writable(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(2)
        ));
        assert!(is_prop_value_writable(
            nikon::LIVE_VIEW_AF_FOCUS,
            &PropValue::UInt8(4)
        ));

        let lv_area_desc = DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_AREA,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(2),
            current_value: PropValue::UInt8(1),
            form: PropForm::Range {
                min: PropValue::UInt8(0),
                max: PropValue::UInt8(4),
                step: PropValue::UInt8(1),
            },
        };
        assert_eq!(
            parse_prop_value_for_desc(&lv_area_desc, "face-priority").unwrap(),
            PropValue::UInt8(0)
        );
        assert_eq!(
            parse_prop_value_for_desc(&lv_area_desc, "normal").unwrap(),
            PropValue::UInt8(2)
        );
    }

    #[test]
    fn rejects_invalid_prop_desc_flags() {
        let mut raw = Vec::new();
        encode_u16(0x5001, &mut raw);
        encode_u16(DataTypeCode::UINT8.0, &mut raw);
        encode_u8(0x09, &mut raw); // invalid access
        assert_eq!(
            DevicePropDesc::parse(&raw).unwrap_err(),
            PtpError::InvalidAccessMode(0x09)
        );

        let mut raw_form = Vec::new();
        encode_u16(0x5001, &mut raw_form);
        encode_u16(DataTypeCode::UINT8.0, &mut raw_form);
        encode_u8(0x00, &mut raw_form);
        encode_u8(100, &mut raw_form);
        encode_u8(80, &mut raw_form);
        encode_u8(0x07, &mut raw_form); // invalid form
        assert_eq!(
            DevicePropDesc::parse(&raw_form).unwrap_err(),
            PtpError::InvalidFormFlag(0x07)
        );
    }
}
