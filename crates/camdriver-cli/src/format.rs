//! Formatting and validation utilities for CLI tables, properties, storage, and events.

use core::fmt::Write as _;
use std::path::Path;

use ptp_core::{
    DevicePropCode, DevicePropDesc, EventCode, EventRecord, PropAccess, PropForm, PropValue,
    format_prop_value, nikon,
};

/// A single row displayed by `camdriver props`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropRow {
    pub code: String,
    pub alias: String,
    pub name: String,
    pub access: String,
    pub current: String,
    pub allowed: String,
}

impl PropRow {
    /// Builds a table row from a decoded [`DevicePropDesc`].
    #[must_use]
    pub fn from_desc(desc: &DevicePropDesc) -> Self {
        Self {
            code: format!("0x{:04X}", desc.code.0),
            alias: desc.code.alias().unwrap_or("-").to_owned(),
            name: prop_display_name(desc.code).to_owned(),
            access: format_access(desc.access).to_owned(),
            current: format_prop_value(desc.code, &desc.current_value),
            allowed: format_allowed_summary(desc.code, &desc.form),
        }
    }

    /// Builds a placeholder row when a camera advertises a property that failed to read.
    #[must_use]
    pub fn unavailable(code: DevicePropCode, reason: &str) -> Self {
        Self {
            code: format!("0x{:04X}", code.0),
            alias: code.alias().unwrap_or("-").to_owned(),
            name: prop_display_name(code).to_owned(),
            access: "-".to_owned(),
            current: format!("<{reason}>"),
            allowed: "-".to_owned(),
        }
    }
}

/// Returns the canonical human-readable name for standard or `Nikon` properties.
#[must_use]
pub const fn prop_display_name(code: DevicePropCode) -> &'static str {
    if let Some(name) = code.standard_name() {
        name
    } else if let Some(name) = nikon::prop_name(code) {
        name
    } else {
        "-"
    }
}

/// Returns `"RW"` or `"RO"` for table display.
#[must_use]
pub const fn format_access(access: PropAccess) -> &'static str {
    match access {
        PropAccess::ReadOnly => "RO",
        PropAccess::ReadWrite => "RW",
    }
}

/// Formats a compact summary of a property's allowed-value constraint for table output.
#[must_use]
pub fn format_allowed_summary(code: DevicePropCode, form: &PropForm) -> String {
    match form {
        PropForm::None => "-".to_owned(),
        PropForm::Range { min, max, step } => {
            format!(
                "{}..={} (step {step})",
                format_prop_value(code, min),
                format_prop_value(code, max)
            )
        }
        PropForm::Enum(values) => {
            const MAX_INLINE: usize = 4;
            if values.is_empty() {
                return "[]".to_owned();
            }
            let mut out = String::new();
            for (i, val) in values.iter().take(MAX_INLINE).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format_prop_value(code, val));
            }
            if values.len() > MAX_INLINE {
                let _ = write!(out, ", ... ({} total)", values.len());
            }
            out
        }
    }
}

/// Formats all allowed choices of a property for detailed `camdriver get` output.
#[must_use]
pub fn format_allowed_detail(code: DevicePropCode, form: &PropForm) -> Vec<String> {
    match form {
        PropForm::None => Vec::new(),
        PropForm::Range { min, max, step } => vec![
            format!("min  : {} (raw: {min})", format_prop_value(code, min)),
            format!("max  : {} (raw: {max})", format_prop_value(code, max)),
            format!("step : {step}"),
        ],
        PropForm::Enum(values) => values
            .iter()
            .map(|val| {
                let formatted = format_prop_value(code, val);
                let raw = val.to_string();
                if formatted == raw {
                    raw
                } else {
                    format!("{raw} ({formatted})")
                }
            })
            .collect(),
    }
}

/// Renders an aligned plain-text table for `camdriver props`.
#[must_use]
pub fn format_props_table(rows: &[PropRow]) -> String {
    let headers = ["Code", "Alias", "Name", "Access", "Current", "Allowed"];
    let mut widths = headers.map(str::len);

    for row in rows {
        let cols = [
            row.code.len(),
            row.alias.len(),
            row.name.len(),
            row.access.len(),
            row.current.len(),
            row.allowed.len(),
        ];
        for (w, len) in widths.iter_mut().zip(cols) {
            if len > *w {
                *w = len;
            }
        }
    }

    let mut out = String::new();
    let [w0, w1, w2, w3, w4, w5] = widths;
    let [h0, h1, h2, h3, h4, h5] = headers;
    let _ = writeln!(
        out,
        "{h0:<w0$}  {h1:<w1$}  {h2:<w2$}  {h3:<w3$}  {h4:<w4$}  {h5}"
    );
    let _ = writeln!(
        out,
        "{:-<w0$}  {:-<w1$}  {:-<w2$}  {:-<w3$}  {:-<w4$}  {:-<w5$}",
        "", "", "", "", "", ""
    );
    for row in rows {
        let _ = writeln!(
            out,
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {:<w4$}  {}",
            row.code, row.alias, row.name, row.access, row.current, row.allowed
        );
    }
    out
}

/// Formats a byte count using binary IEC units (`B`, `KiB`, `MiB`, `GiB`).
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        let whole = bytes / GIB;
        let tenth = ((bytes % GIB) * 10) / GIB;
        format!("{whole}.{tenth} GiB")
    } else if bytes >= MIB {
        let whole = bytes / MIB;
        let tenth = ((bytes % MIB) * 10) / MIB;
        format!("{whole}.{tenth} MiB")
    } else if bytes >= KIB {
        let whole = bytes / KIB;
        let tenth = ((bytes % KIB) * 10) / KIB;
        format!("{whole}.{tenth} KiB")
    } else {
        format!("{bytes} B")
    }
}

/// Formats a human-readable camera model display name, avoiding duplicate `"Nikon"` prefixes.
#[must_use]
pub fn format_model_display(manufacturer: &str, model: &str) -> String {
    let trimmed_model = model.trim();
    if trimmed_model.is_empty() {
        "PTP Camera".to_owned()
    } else if manufacturer.to_ascii_lowercase().contains("nikon")
        && !trimmed_model.to_ascii_lowercase().contains("nikon")
    {
        format!("Nikon {trimmed_model}")
    } else {
        trimmed_model.to_owned()
    }
}

/// Returns a human-readable name for ISO 15740 `StorageType` codes.
#[must_use]
pub const fn format_storage_type(storage_type: u16) -> &'static str {
    match storage_type {
        0x0001 => "Fixed ROM",
        0x0002 => "Removable ROM",
        0x0003 => "Fixed RAM",
        0x0004 => "Removable RAM",
        _ => "Unknown",
    }
}

/// Returns a human-readable name for ISO 15740 `AccessCapability` codes.
#[must_use]
pub const fn format_storage_access(access: u16) -> &'static str {
    match access {
        0x0000 => "ReadWrite",
        0x0001 => "ReadOnly",
        0x0002 => "ReadOnly+Delete",
        _ => "Unknown",
    }
}

/// Formats an ISO 15740 `YYYYMMDDTHHMMSS` timestamp as `YYYY-MM-DD HH:MM:SS`.
#[must_use]
pub fn format_object_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "-".to_owned();
    }
    if let (Some(year), Some(month), Some(day), Some("T"), Some(hour), Some(min), Some(sec)) = (
        trimmed.get(0..4),
        trimmed.get(4..6),
        trimmed.get(6..8),
        trimmed.get(8..9),
        trimmed.get(9..11),
        trimmed.get(11..13),
        trimmed.get(13..15),
    ) && trimmed.len() >= 15
    {
        return format!("{year}-{month}-{day} {hour}:{min}:{sec}");
    }
    trimmed.to_owned()
}

/// Formats a normalized PTP [`EventRecord`] for `camdriver events`.
#[must_use]
pub fn format_event_record(event: &EventRecord) -> String {
    let mut out = format!("{}", event.code);
    let params = event.params();
    if !params.is_empty() {
        out.push_str(" [");
        for (i, &p) in params.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            if event.code == EventCode::DEVICE_PROP_CHANGED
                && i == 0
                && let Ok(code_u16) = u16::try_from(p)
            {
                let prop = DevicePropCode(code_u16);
                let _ = write!(out, "{prop}");
            } else {
                let _ = write!(out, "0x{p:08X}");
            }
        }
        out.push(']');
    }
    out
}

/// Validates a parsed [`PropValue`] against the enum or range constraints in `desc`.
pub fn validate_prop_value(desc: &DevicePropDesc, value: &PropValue) -> Result<(), String> {
    if value.data_type() != desc.data_type {
        return Err(format!(
            "type mismatch: expected {}, got {}",
            desc.data_type,
            value.data_type()
        ));
    }

    match &desc.form {
        PropForm::None => Ok(()),
        PropForm::Enum(allowed) => {
            if allowed.contains(value) {
                Ok(())
            } else {
                Err(format!(
                    "value {value} ({}) is not allowed for {}; allowed values: {}",
                    format_prop_value(desc.code, value),
                    desc.code,
                    format_allowed_summary(desc.code, &desc.form)
                ))
            }
        }
        PropForm::Range { min, max, step } => {
            if let (Some(v), Some(lo), Some(hi), Some(st)) = (
                value_as_i128(value),
                value_as_i128(min),
                value_as_i128(max),
                value_as_i128(step),
            ) {
                if v < lo || v > hi {
                    return Err(format!(
                        "value {value} is out of range [{min}..={max}] for {}",
                        desc.code
                    ));
                }
                if st > 0 && (v - lo) % st != 0 {
                    return Err(format!(
                        "value {value} is not aligned to step {step} from {min} for {}",
                        desc.code
                    ));
                }
                return Ok(());
            }
            if let (Some(v), Some(lo), Some(hi), Some(st)) = (
                value_as_u128(value),
                value_as_u128(min),
                value_as_u128(max),
                value_as_u128(step),
            ) {
                if v < lo || v > hi {
                    return Err(format!(
                        "value {value} is out of range [{min}..={max}] for {}",
                        desc.code
                    ));
                }
                if st > 0 && (v - lo) % st != 0 {
                    return Err(format!(
                        "value {value} is not aligned to step {step} from {min} for {}",
                        desc.code
                    ));
                }
                return Ok(());
            }
            Ok(())
        }
    }
}

fn value_as_i128(val: &PropValue) -> Option<i128> {
    match *val {
        PropValue::Int8(v) => Some(i128::from(v)),
        PropValue::Int16(v) => Some(i128::from(v)),
        PropValue::Int32(v) => Some(i128::from(v)),
        PropValue::Int64(v) => Some(i128::from(v)),
        PropValue::Int128(v) => Some(v),
        PropValue::UInt8(v) => Some(i128::from(v)),
        PropValue::UInt16(v) => Some(i128::from(v)),
        PropValue::UInt32(v) => Some(i128::from(v)),
        PropValue::UInt64(v) => Some(i128::from(v)),
        PropValue::UInt128(v) => i128::try_from(v).ok(),
        _ => None,
    }
}

fn value_as_u128(val: &PropValue) -> Option<u128> {
    match *val {
        PropValue::UInt8(v) => Some(u128::from(v)),
        PropValue::UInt16(v) => Some(u128::from(v)),
        PropValue::UInt32(v) => Some(u128::from(v)),
        PropValue::UInt64(v) => Some(u128::from(v)),
        PropValue::UInt128(v) => Some(v),
        _ => None,
    }
}

/// Strips any directory prefix from a camera-reported filename so writes stay in the target directory.
#[must_use]
pub fn sanitize_filename(name: &str, fallback: &str) -> String {
    let base = Path::new(name.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .map_or_default(|s| s.replace(['/', '\\'], "_"));
    if base.is_empty() || base == "." || base == ".." {
        fallback.to_owned()
    } else {
        base
    }
}

/// Derives a default thumbnail filename from an object's filename and handle.
#[must_use]
pub fn derive_thumb_filename(name: &str, handle: u32) -> String {
    let clean = sanitize_filename(name, "");
    if clean.is_empty() {
        return format!("thumb_{handle:08x}.jpg");
    }
    let stem = Path::new(&clean)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("thumb");
    format!("{stem}_thumb.jpg")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use ptp_core::DataTypeCode;

    use super::*;

    #[test]
    fn formats_bytes_and_dates() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024 + 512 * 1024), "5.5 MiB");
        assert_eq!(format_bytes(64 * 1024 * 1024 * 1024), "64.0 GiB");

        assert_eq!(format_object_date("20261227T020405"), "2026-12-27 02:04:05");
        assert_eq!(
            format_object_date("20261227T020405.0"),
            "2026-12-27 02:04:05"
        );
        assert_eq!(format_object_date(""), "-");
        assert_eq!(format_object_date("custom"), "custom");
    }

    #[test]
    fn formats_model_display_without_duplicate_nikon() {
        assert_eq!(format_model_display("Nikon Corporation", "D850"), "Nikon D850");
        assert_eq!(
            format_model_display("Nikon Corporation", "Nikon Z8"),
            "Nikon Z8"
        );
        assert_eq!(format_model_display("Canon", "EOS R5"), "EOS R5");
        assert_eq!(format_model_display("", ""), "PTP Camera");
    }

    #[test]
    fn formats_props_table_with_alignment() {
        let desc = DevicePropDesc {
            code: DevicePropCode::EXPOSURE_INDEX,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(100),
            current_value: PropValue::UInt16(800),
            form: PropForm::Enum(Box::new([
                PropValue::UInt16(64),
                PropValue::UInt16(100),
                PropValue::UInt16(200),
                PropValue::UInt16(400),
                PropValue::UInt16(800),
            ])),
        };
        let rows = vec![
            PropRow::from_desc(&desc),
            PropRow::unavailable(DevicePropCode::BATTERY_LEVEL, "access denied"),
        ];
        let table = format_props_table(&rows);
        assert!(table.contains("Code"));
        assert!(table.contains("0x500F"));
        assert!(table.contains("iso"));
        assert!(table.contains("ExposureIndex"));
        assert!(table.contains("RW"));
        assert!(table.contains("ISO 800"));
        assert!(table.contains("... (5 total)"));
        assert!(table.contains("<access denied>"));
    }

    #[test]
    fn validates_enum_and_range_values() {
        let enum_desc = DevicePropDesc {
            code: DevicePropCode::EXPOSURE_INDEX,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(100),
            current_value: PropValue::UInt16(100),
            form: PropForm::Enum(Box::new([PropValue::UInt16(100), PropValue::UInt16(800)])),
        };
        assert!(validate_prop_value(&enum_desc, &PropValue::UInt16(800)).is_ok());
        assert!(validate_prop_value(&enum_desc, &PropValue::UInt16(320)).is_err());

        let range_desc = DevicePropDesc {
            code: DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
            data_type: DataTypeCode::INT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::Int16(0),
            current_value: PropValue::Int16(0),
            form: PropForm::Range {
                min: PropValue::Int16(-5000),
                max: PropValue::Int16(5000),
                step: PropValue::Int16(333),
            },
        };
        assert!(validate_prop_value(&range_desc, &PropValue::Int16(-5000)).is_ok());
        assert!(validate_prop_value(&range_desc, &PropValue::Int16(-4667)).is_ok());
        assert!(validate_prop_value(&range_desc, &PropValue::Int16(-5001)).is_err());
        assert!(validate_prop_value(&range_desc, &PropValue::Int16(-4999)).is_err());
    }

    #[test]
    fn formats_events_and_sanitizes_filenames() {
        let evt = EventRecord {
            code: EventCode::DEVICE_PROP_CHANGED,
            params: [u32::from(DevicePropCode::EXPOSURE_INDEX.0), 0, 0],
            param_count: 1,
        };
        let rendered = format_event_record(&evt);
        assert!(rendered.contains("DevicePropChanged"));
        assert!(rendered.contains("0x500F (ExposureIndex)"));

        assert_eq!(sanitize_filename("../../evil/DSC_0001.JPG", "x.jpg"), "DSC_0001.JPG");
        assert_eq!(sanitize_filename("", "capture.jpg"), "capture.jpg");
        assert_eq!(derive_thumb_filename("DSC_0001.NEF", 0x10), "DSC_0001_thumb.jpg");
        assert_eq!(derive_thumb_filename("", 0x10), "thumb_00000010.jpg");
    }
}
