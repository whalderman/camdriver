//! Zero-dependency TOML parser/serializer and built-in studio presets for `studio.toml`.

use std::env;
use std::fs;
use std::path::PathBuf;

use camdriver_frame::StreamTrim;
use ptp_core::{DevicePropCode, nikon};

const CONFIG_SUBDIR: &str = "camdriver";
const CONFIG_FILE: &str = "studio.toml";

/// Persisted UI overlay, trim, and preset preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct UiPreferences {
    pub show_crop_16x9: bool,
    pub show_thirds: bool,
    pub show_histogram: bool,
    pub show_zebras: bool,
    pub show_peaking: bool,
    pub mirror_horizontal: bool,
    pub ghost_opacity: u8,
    pub auto_start_webcam: bool,
    pub keep_lv_awake: bool,
    pub auto_reconnect: bool,
    pub trim: StreamTrim,
    pub active_preset: Option<String>,
    pub export_dir: Option<String>,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            show_crop_16x9: true,
            show_thirds: false,
            show_histogram: false,
            show_zebras: false,
            show_peaking: false,
            mirror_horizontal: false,
            ghost_opacity: 0,
            auto_start_webcam: true,
            keep_lv_awake: true,
            auto_reconnect: true,
            trim: StreamTrim::default(),
            active_preset: Some("Webcam Call".to_owned()),
            export_dir: None,
        }
    }
}

/// Named bundle of camera properties and stream trim offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioPreset {
    pub name: String,
    pub description: String,
    pub props: Vec<(u16, i64)>,
    pub trim: StreamTrim,
}

/// Complete persisted studio configuration loaded from `studio.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioConfig {
    pub ui: UiPreferences,
    pub presets: Vec<StudioPreset>,
}

impl Default for StudioConfig {
    fn default() -> Self {
        Self {
            ui: UiPreferences::default(),
            presets: default_presets(),
        }
    }
}

/// Returns the built-in default presets (`"Webcam Call"` and `"Manual Studio"`).
#[must_use]
pub fn default_presets() -> Vec<StudioPreset> {
    vec![
        StudioPreset {
            name: "Webcam Call".to_owned(),
            description: "Balanced auto exposure, Auto WB, and soft contrast for video calls."
                .to_owned(),
            props: vec![
                (DevicePropCode::EXPOSURE_PROGRAM_MODE.0, 0x0002),
                (DevicePropCode::WHITE_BALANCE.0, 0x0002),
                (nikon::ISO_AUTO.0, 1),
                (nikon::ACTIVE_PIC_CTRL_ITEM.0, 2),
            ],
            trim: StreamTrim::new(4, -6, 2),
        },
        StudioPreset {
            name: "Manual Studio".to_owned(),
            description: "Manual exposure, Daylight WB, base ISO 100, and neutral stream trim."
                .to_owned(),
            props: vec![
                (DevicePropCode::EXPOSURE_PROGRAM_MODE.0, 0x0001),
                (DevicePropCode::WHITE_BALANCE.0, 0x0004),
                (nikon::ISO_AUTO.0, 0),
                (DevicePropCode::EXPOSURE_INDEX.0, 100),
                (nikon::ACTIVE_PIC_CTRL_ITEM.0, 1),
            ],
            trim: StreamTrim::default(),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Root,
    Ui,
    Preset,
    Unknown,
}

/// Parses a `studio.toml` document leniently, ignoring unknown keys/sections,
/// comments, and blank lines, and clamping numeric values to valid ranges.
#[must_use]
pub fn parse_studio_toml(input: &str) -> StudioConfig {
    let mut ui = UiPreferences::default();
    let mut parsed_presets: Vec<StudioPreset> = Vec::new();
    let mut current_preset: Option<StudioPreset> = None;
    let mut section = Section::Root;
    let mut trim_b = ui.trim.brightness;
    let mut trim_c = ui.trim.contrast;
    let mut trim_w = ui.trim.warmth;
    let mut saw_preset_section = false;

    for raw_line in input.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            flush_preset(&mut current_preset, &mut parsed_presets);
            section = match line {
                "[ui]" => Section::Ui,
                "[[preset]]" => {
                    saw_preset_section = true;
                    current_preset = Some(StudioPreset {
                        name: String::new(),
                        description: String::new(),
                        props: Vec::new(),
                        trim: StreamTrim::default(),
                    });
                    Section::Preset
                }
                _ => Section::Unknown,
            };
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        match section {
            Section::Ui => apply_ui_key(&mut ui, &mut trim_b, &mut trim_c, &mut trim_w, key, val),
            Section::Preset => {
                if let Some(preset) = current_preset.as_mut() {
                    apply_preset_key(preset, key, val);
                }
            }
            Section::Root | Section::Unknown => {}
        }
    }

    flush_preset(&mut current_preset, &mut parsed_presets);
    ui.trim = StreamTrim::new(trim_b, trim_c, trim_w);

    let presets = if saw_preset_section && !parsed_presets.is_empty() {
        parsed_presets
    } else {
        default_presets()
    };

    StudioConfig { ui, presets }
}

fn apply_ui_key(
    ui: &mut UiPreferences,
    trim_b: &mut i8,
    trim_c: &mut i8,
    trim_w: &mut i8,
    key: &str,
    val: &str,
) {
    match key {
        "show_crop_16x9" => {
            if let Some(b) = parse_bool(val) {
                ui.show_crop_16x9 = b;
            }
        }
        "show_thirds" => {
            if let Some(b) = parse_bool(val) {
                ui.show_thirds = b;
            }
        }
        "show_histogram" => {
            if let Some(b) = parse_bool(val) {
                ui.show_histogram = b;
            }
        }
        "show_zebras" => {
            if let Some(b) = parse_bool(val) {
                ui.show_zebras = b;
            }
        }
        "show_peaking" => {
            if let Some(b) = parse_bool(val) {
                ui.show_peaking = b;
            }
        }
        "mirror_horizontal" => {
            if let Some(b) = parse_bool(val) {
                ui.mirror_horizontal = b;
            }
        }
        "ghost_opacity" => {
            if let Some(n) = parse_int(val) {
                ui.ghost_opacity = u8::try_from(n.clamp(0, 255)).unwrap_or(0);
            }
        }
        "auto_start_webcam" => {
            if let Some(b) = parse_bool(val) {
                ui.auto_start_webcam = b;
            }
        }
        "keep_lv_awake" => {
            if let Some(b) = parse_bool(val) {
                ui.keep_lv_awake = b;
            }
        }
        "auto_reconnect" => {
            if let Some(b) = parse_bool(val) {
                ui.auto_reconnect = b;
            }
        }
        "brightness" => {
            if let Some(n) = parse_int(val) {
                *trim_b = clamp_i8_trim(n);
            }
        }
        "contrast" => {
            if let Some(n) = parse_int(val) {
                *trim_c = clamp_i8_trim(n);
            }
        }
        "warmth" => {
            if let Some(n) = parse_int(val) {
                *trim_w = clamp_i8_trim(n);
            }
        }
        "active_preset" => {
            if let Some(s) = parse_string(val) {
                ui.active_preset = (!s.trim().is_empty()).then_some(s);
            }
        }
        "export_dir" => {
            if let Some(s) = parse_string(val) {
                ui.export_dir = (!s.trim().is_empty()).then_some(s);
            }
        }
        _ => {}
    }
}

fn apply_preset_key(preset: &mut StudioPreset, key: &str, val: &str) {
    match key {
        "name" => {
            if let Some(s) = parse_string(val) {
                preset.name = s;
            }
        }
        "description" => {
            if let Some(s) = parse_string(val) {
                preset.description = s;
            }
        }
        "brightness" => {
            if let Some(n) = parse_int(val) {
                preset.trim = StreamTrim::new(
                    clamp_i8_trim(n),
                    preset.trim.contrast,
                    preset.trim.warmth,
                );
            }
        }
        "contrast" => {
            if let Some(n) = parse_int(val) {
                preset.trim = StreamTrim::new(
                    preset.trim.brightness,
                    clamp_i8_trim(n),
                    preset.trim.warmth,
                );
            }
        }
        "warmth" => {
            if let Some(n) = parse_int(val) {
                preset.trim = StreamTrim::new(
                    preset.trim.brightness,
                    preset.trim.contrast,
                    clamp_i8_trim(n),
                );
            }
        }
        other => {
            if let Some(code_str) = other.strip_prefix("prop.")
                && let Some(code) = parse_prop_code(code_str)
                && let Some(v) = parse_int(val)
            {
                if let Some(entry) = preset.props.iter_mut().find(|(c, _)| *c == code) {
                    entry.1 = v;
                } else {
                    preset.props.push((code, v));
                }
            }
        }
    }
}

/// Serializes a [`StudioConfig`] into deterministic, human-editable TOML.
#[must_use]
pub fn serialize_studio_toml(cfg: &StudioConfig) -> String {
    use core::fmt::Write as _;

    let trim = StreamTrim::new(cfg.ui.trim.brightness, cfg.ui.trim.contrast, cfg.ui.trim.warmth);
    let mut out = String::with_capacity(512);
    out.push_str("[ui]\n");
    let _ = writeln!(out, "show_crop_16x9 = {}", cfg.ui.show_crop_16x9);
    let _ = writeln!(out, "show_thirds = {}", cfg.ui.show_thirds);
    let _ = writeln!(out, "show_histogram = {}", cfg.ui.show_histogram);
    let _ = writeln!(out, "show_zebras = {}", cfg.ui.show_zebras);
    let _ = writeln!(out, "show_peaking = {}", cfg.ui.show_peaking);
    let _ = writeln!(out, "mirror_horizontal = {}", cfg.ui.mirror_horizontal);
    let _ = writeln!(out, "ghost_opacity = {}", cfg.ui.ghost_opacity);
    let _ = writeln!(out, "auto_start_webcam = {}", cfg.ui.auto_start_webcam);
    let _ = writeln!(out, "keep_lv_awake = {}", cfg.ui.keep_lv_awake);
    let _ = writeln!(out, "auto_reconnect = {}", cfg.ui.auto_reconnect);
    let _ = writeln!(out, "brightness = {}", trim.brightness);
    let _ = writeln!(out, "contrast = {}", trim.contrast);
    let _ = writeln!(out, "warmth = {}", trim.warmth);
    if let Some(active) = cfg.ui.active_preset.as_deref() {
        let _ = writeln!(out, "active_preset = \"{}\"", escape_toml_string(active));
    }
    if let Some(dir) = cfg.ui.export_dir.as_deref() {
        let _ = writeln!(out, "export_dir = \"{}\"", escape_toml_string(dir));
    }

    for preset in &cfg.presets {
        let p_trim = StreamTrim::new(preset.trim.brightness, preset.trim.contrast, preset.trim.warmth);
        out.push_str("\n[[preset]]\n");
        let _ = writeln!(out, "name = \"{}\"", escape_toml_string(&preset.name));
        let _ = writeln!(
            out,
            "description = \"{}\"",
            escape_toml_string(&preset.description)
        );
        let _ = writeln!(out, "brightness = {}", p_trim.brightness);
        let _ = writeln!(out, "contrast = {}", p_trim.contrast);
        let _ = writeln!(out, "warmth = {}", p_trim.warmth);
        for &(code, value) in &preset.props {
            let _ = writeln!(out, "prop.0x{code:04X} = {value}");
        }
    }

    out
}

/// Resolves `$XDG_CONFIG_HOME/camdriver/studio.toml` with fallback to `$HOME/.config/camdriver/studio.toml`.
#[must_use]
pub fn config_path() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join(CONFIG_SUBDIR).join(CONFIG_FILE));
    }
    let home = env::var("HOME").ok()?;
    if home.trim().is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".config")
            .join(CONFIG_SUBDIR)
            .join(CONFIG_FILE),
    )
}

/// Loads `studio.toml` from disk, falling back to [`StudioConfig::default`] when absent or unreadable.
#[must_use]
pub fn load_config() -> StudioConfig {
    let Some(path) = config_path() else {
        return StudioConfig::default();
    };
    let Ok(contents) = fs::read_to_string(path) else {
        return StudioConfig::default();
    };
    parse_studio_toml(&contents)
}

/// Persists `cfg` to `studio.toml` and returns the written path.
pub fn save_config(cfg: &StudioConfig) -> Result<PathBuf, String> {
    let path = config_path().ok_or_else(|| "could not resolve XDG config directory".to_owned())?;
    let parent = path
        .parent()
        .ok_or_else(|| "config path has no parent directory".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    let content = serialize_studio_toml(cfg);
    let tmp_path = parent.join(format!("{CONFIG_FILE}.tmp"));
    fs::write(&tmp_path, content)
        .map_err(|err| format!("failed to write {}: {err}", tmp_path.display()))?;
    fs::rename(&tmp_path, &path)
        .map_err(|err| format!("failed to replace {}: {err}", path.display()))?;
    Ok(path)
}

fn flush_preset(slot: &mut Option<StudioPreset>, out: &mut Vec<StudioPreset>) {
    if let Some(preset) = slot.take()
        && !preset.name.trim().is_empty()
    {
        out.push(preset);
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return line.get(..idx).unwrap_or(line),
            _ => {}
        }
    }
    line
}

fn parse_bool(val: &str) -> Option<bool> {
    match val {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_int(val: &str) -> Option<i64> {
    let clean = val.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16).ok()
    } else {
        clean.parse::<i64>().ok()
    }
}

fn parse_prop_code(raw: &str) -> Option<u16> {
    let clean = raw.trim();
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u16::from_str_radix(hex, 16).ok()
    } else {
        clean.parse::<u16>().ok()
    }
}

fn clamp_i8_trim(n: i64) -> i8 {
    i8::try_from(n.clamp(-50, 50)).unwrap_or(0)
}

fn parse_string(val: &str) -> Option<String> {
    let inner = val.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

fn escape_toml_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_default_config_and_custom_presets() {
        let mut cfg = StudioConfig::default();
        assert!(cfg.ui.auto_start_webcam);
        cfg.ui.show_thirds = true;
        cfg.ui.show_histogram = true;
        cfg.ui.mirror_horizontal = true;
        cfg.ui.ghost_opacity = 120;
        cfg.ui.trim = StreamTrim::new(10, -15, 7);
        cfg.ui.export_dir = Some("/tmp/my \"shots\"".to_owned());
        cfg.presets.push(StudioPreset {
            name: "Product Macro".to_owned(),
            description: "Crisp manual studio setup #1".to_owned(),
            props: vec![(0x500F, 64), (0x5005, 0x0004)],
            trim: StreamTrim::new(0, 8, -4),
        });

        let toml = serialize_studio_toml(&cfg);
        let reparsed = parse_studio_toml(&toml);
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn ignores_unknown_keys_comments_and_clamps_out_of_range() {
        let raw = r#"
# Top-level comment
bogus_root = 123

[unknown_section]
foo = "bar"

[ui]
show_crop_16x9 = false # trailing comment
show_zebras = true
future_flag = true
ghost_opacity = 999
brightness = -999
contrast = 250
warmth = 77
active_preset = "Manual Studio"

[[preset]]
name = ""
description = "Empty name should be skipped"

[[preset]]
name = "Night"
description = "Low-light preset #2"
brightness = 120
contrast = -120
warmth = 80
prop.0x500F = 1600
unknown_preset_key = "ignored"
"#;

        let cfg = parse_studio_toml(raw);
        assert!(!cfg.ui.show_crop_16x9);
        assert!(cfg.ui.show_zebras);
        assert_eq!(cfg.ui.ghost_opacity, 255);
        assert_eq!(cfg.ui.trim, StreamTrim::new(-50, 50, 50));
        assert_eq!(cfg.ui.active_preset.as_deref(), Some("Manual Studio"));
        assert_eq!(cfg.presets.len(), 1);
        assert_eq!(cfg.presets[0].name, "Night");
        assert_eq!(cfg.presets[0].description, "Low-light preset #2");
        assert_eq!(cfg.presets[0].trim, StreamTrim::new(50, -50, 50));
        assert_eq!(cfg.presets[0].props, vec![(0x500F, 1600)]);
    }

    #[test]
    fn partial_config_keeps_default_presets() {
        let cfg = parse_studio_toml("[ui]\nshow_peaking = true\n");
        assert!(cfg.ui.show_peaking);
        assert_eq!(cfg.presets.len(), 2);
        assert_eq!(cfg.presets[0].name, "Webcam Call");
        assert_eq!(cfg.presets[1].name, "Manual Studio");
    }
}
