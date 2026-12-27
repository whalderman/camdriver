//! Device property inspection, writing, and reset commands.

use camdriver_usb::{CameraSelector, UsbPtpSession};
use ptp_core::{
    DevicePropCode, PropAccess, format_prop_value, nikon, parse_prop_value_for_desc,
};

use crate::format::{
    PropRow, format_access, format_allowed_detail, format_props_table, prop_display_name,
    validate_prop_value,
};

/// Combines standard device properties with vendor properties, sorting and deduplicating.
///
/// When `include_all` is `false`, only named `Nikon` vendor properties are included.
#[must_use]
pub fn collect_prop_codes(standard: &[u16], vendor: &[u16], include_all: bool) -> Vec<u16> {
    let mut codes: Vec<u16> = standard.to_vec();
    for &raw in vendor {
        if (include_all || nikon::prop_name(DevicePropCode(raw)).is_some()) && !codes.contains(&raw)
        {
            codes.push(raw);
        }
    }
    codes.sort_unstable();
    codes
}

/// Lists supported device properties in an aligned table.
///
/// When `include_all` is `true`, unnamed vendor property codes returned by `0x90CA`
/// (`GetVendorPropCodes`) are included alongside standard and named `Nikon` codes.
pub fn cmd_props(
    selector: &CameraSelector,
    include_all: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let info = session.device_info()?;

    let vendor_codes = session.nikon_vendor_prop_codes().unwrap_or_default();
    let codes = collect_prop_codes(&info.device_properties_supported, &vendor_codes, include_all);

    if codes.is_empty() {
        println!("Camera reported no supported device properties.");
        return Ok(());
    }

    let mut rows = Vec::with_capacity(codes.len());
    for raw in codes {
        let code = DevicePropCode(raw);
        let row = match session.get_prop_desc(code) {
            Ok(desc) => PropRow::from_desc(&desc),
            Err(err) => PropRow::unavailable(code, &err.to_string()),
        };
        rows.push(row);
    }

    print!("{}", format_props_table(&rows));
    Ok(())
}

/// Prints a detailed readout of a single property and its allowed values.
pub fn cmd_get(selector: &CameraSelector, prop: DevicePropCode) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let desc = session.get_prop_desc(prop)?;

    println!("Code    : 0x{:04X}", desc.code.0);
    println!("Name    : {}", prop_display_name(desc.code));
    println!("Alias   : {}", desc.code.alias().unwrap_or("-"));
    println!("Type    : {}", desc.data_type);
    println!(
        "Access  : {} ({:?})",
        format_access(desc.access),
        desc.access
    );
    println!(
        "Current : {} (raw: {})",
        format_prop_value(desc.code, &desc.current_value),
        desc.current_value
    );
    println!(
        "Default : {} (raw: {})",
        format_prop_value(desc.code, &desc.default_value),
        desc.default_value
    );

    let details = format_allowed_detail(desc.code, &desc.form);
    if details.is_empty() {
        println!("Allowed : (unconstrained)");
    } else {
        println!("Allowed :");
        for line in details {
            println!("  {line}");
        }
    }

    Ok(())
}

/// Parses, validates, writes, and reads back a device property value.
pub fn cmd_set(
    selector: &CameraSelector,
    prop: DevicePropCode,
    raw_value: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let desc = session.get_prop_desc(prop)?;

    if desc.access == PropAccess::ReadOnly {
        return Err(format!("property {} is read-only", desc.code).into());
    }

    let parsed = parse_prop_value_for_desc(&desc, raw_value)?;
    validate_prop_value(&desc, &parsed)?;

    session.set_prop_value(prop, &parsed)?;
    let updated = session.get_prop_value(prop, desc.data_type)?;
    println!(
        "{} = {} (raw: {updated})",
        prop,
        format_prop_value(prop, &updated)
    );
    Ok(())
}

/// Resets a device property to its factory default and prints the updated value.
pub fn cmd_reset(
    selector: &CameraSelector,
    prop: DevicePropCode,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    session.reset_prop_value(prop)?;
    let desc = session.get_prop_desc(prop)?;
    println!(
        "{} reset to {} (raw: {})",
        prop,
        format_prop_value(prop, &desc.current_value),
        desc.current_value
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_prop_codes_filters_unnamed_vendor_codes_unless_all() {
        let standard = [DevicePropCode::EXPOSURE_INDEX.0, DevicePropCode::BATTERY_LEVEL.0];
        let unnamed_vendor = 0xD999;
        let named_vendor = nikon::LIVE_VIEW_IMAGE_SIZE.0;
        let vendor = [
            unnamed_vendor,
            named_vendor,
            DevicePropCode::EXPOSURE_INDEX.0,
        ];

        let default_codes = collect_prop_codes(&standard, &vendor, false);
        assert_eq!(
            default_codes,
            vec![
                DevicePropCode::BATTERY_LEVEL.0,
                DevicePropCode::EXPOSURE_INDEX.0,
                named_vendor,
            ]
        );

        let all_codes = collect_prop_codes(&standard, &vendor, true);
        assert_eq!(
            all_codes,
            vec![
                DevicePropCode::BATTERY_LEVEL.0,
                DevicePropCode::EXPOSURE_INDEX.0,
                named_vendor,
                unnamed_vendor,
            ]
        );
    }
}
