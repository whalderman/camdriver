//! Desktop entry and scalable icon installation for `camdriver-gui`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const DESKTOP_ENTRY_TEMPLATE: &str = include_str!("../../../contrib/camdriver-gui.desktop");
const DESKTOP_ICON_SVG: &str = include_str!("../../../contrib/camdriver-gui.svg");
const DESKTOP_FILE_NAME: &str = "camdriver-gui.desktop";
const ICON_FILE_NAME: &str = "camdriver-gui.svg";
const DEFAULT_EXEC: &str = "camdriver-gui";

/// Escapes an executable path for the `Exec=` key of a freedesktop desktop entry.
fn escape_exec_value(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| ch != '\r' && ch != '\n')
        .collect();
    let trimmed = cleaned.trim();
    let target = if trimmed.is_empty() {
        DEFAULT_EXEC
    } else {
        trimmed
    };

    let field_escaped = target.replace('%', "%%");
    let needs_quoting = field_escaped.chars().any(|ch| {
        ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\'' | '\\' | '`' | '$' | ';' | '&' | '|' | '<' | '>' | '(' | ')' | '*' | '?'
                    | '#' | '~'
            )
    });

    if !needs_quoting {
        return field_escaped;
    }

    let mut quoted = String::with_capacity(field_escaped.len() + 4);
    quoted.push('"');
    for ch in field_escaped.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

/// Renders the `camdriver-gui.desktop` file content with a normalized, escaped `Exec=` path.
#[must_use]
pub fn render_desktop_entry(exec_path: &str) -> String {
    let escaped = escape_exec_value(exec_path);
    let mut out = String::with_capacity(DESKTOP_ENTRY_TEMPLATE.len() + escaped.len());
    let mut replaced = false;

    for line in DESKTOP_ENTRY_TEMPLATE.lines() {
        if line.starts_with("Exec=") {
            out.push_str("Exec=");
            out.push_str(&escaped);
            replaced = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }

    if !replaced {
        out.push_str("Exec=");
        out.push_str(&escaped);
        out.push('\n');
    }

    out
}

/// Installs the desktop entry and scalable SVG icon beneath `data_home`.
///
/// Returns `(desktop_file_path, icon_file_path)` on success.
pub fn install_desktop_files_to(
    data_home: &Path,
    exec_path: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let apps_dir = data_home.join("applications");
    let icons_dir = data_home
        .join("icons")
        .join("hicolor")
        .join("scalable")
        .join("apps");

    fs::create_dir_all(&apps_dir)
        .map_err(|err| format!("failed to create '{}': {err}", apps_dir.display()))?;
    fs::create_dir_all(&icons_dir)
        .map_err(|err| format!("failed to create '{}': {err}", icons_dir.display()))?;

    let desktop_path = apps_dir.join(DESKTOP_FILE_NAME);
    let icon_path = icons_dir.join(ICON_FILE_NAME);
    let desktop_contents = render_desktop_entry(exec_path);

    fs::write(&desktop_path, desktop_contents)
        .map_err(|err| format!("failed to write '{}': {err}", desktop_path.display()))?;
    fs::write(&icon_path, DESKTOP_ICON_SVG)
        .map_err(|err| format!("failed to write '{}': {err}", icon_path.display()))?;

    Ok((desktop_path, icon_path))
}

fn resolve_data_home() -> Result<PathBuf, String> {
    if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg));
    }
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "neither XDG_DATA_HOME nor HOME is set".to_owned())?;
    Ok(PathBuf::from(home).join(".local").join("share"))
}

fn resolve_gui_exec_path() -> String {
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(DEFAULT_EXEC);
        if sibling.is_file() {
            return sibling.to_string_lossy().into_owned();
        }
    }
    DEFAULT_EXEC.to_owned()
}

/// Installs `camdriver-gui.desktop` and `camdriver-gui.svg` for the current user.
pub fn cmd_install_desktop() -> Result<(), Box<dyn std::error::Error>> {
    let data_home = resolve_data_home()?;
    let exec_path = resolve_gui_exec_path();
    let (desktop_path, icon_path) = install_desktop_files_to(&data_home, &exec_path)?;

    println!("Installed desktop entry: {}", desktop_path.display());
    println!("Installed icon         : {}", icon_path.display());
    println!("Exec                   : {}", escape_exec_value(&exec_path));
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        env::temp_dir().join(format!(
            "camdriver-desktop-test-{label}-{}-{nanos}-{id}",
            std::process::id()
        ))
    }

    #[test]
    fn renders_plain_and_escaped_exec_paths() {
        let plain = render_desktop_entry("camdriver-gui");
        assert!(plain.contains("Exec=camdriver-gui\n"));
        assert!(plain.contains("Name=Camdriver Studio\n"));
        assert!(plain.contains("Icon=camdriver-gui\n"));
        assert!(plain.contains("StartupWMClass=camdriver-gui\n"));

        let abs = render_desktop_entry("/usr/local/bin/camdriver-gui");
        assert!(abs.contains("Exec=/usr/local/bin/camdriver-gui\n"));

        let spaced = render_desktop_entry("/opt/My Apps/camdriver-gui");
        assert!(spaced.contains("Exec=\"/opt/My Apps/camdriver-gui\"\n"));

        let special = render_desktop_entry("/tmp/a$b\"`\\100%/camdriver-gui");
        assert!(special.contains("Exec=\"/tmp/a\\$b\\\"\\`\\\\100%%/camdriver-gui\"\n"));

        let blank = render_desktop_entry("   \n\r  ");
        assert!(blank.contains("Exec=camdriver-gui\n"));

        let injected = render_desktop_entry("camdriver-gui\nCategories=Bad;");
        assert!(injected.contains("Exec=\"camdriver-guiCategories=Bad;\"\n"));
        assert_eq!(injected.matches("\nCategories=").count(), 1);
        assert_eq!(injected.matches("Categories=").count(), 2);
    }

    #[test]
    fn installs_desktop_entry_and_svg_icon_to_isolated_data_home() {
        let data_home = unique_temp_dir("install");
        let exec_path = "/opt/camdriver studio/camdriver-gui";

        let (desktop_path, icon_path) =
            install_desktop_files_to(&data_home, exec_path).unwrap();

        assert_eq!(
            desktop_path,
            data_home.join("applications").join("camdriver-gui.desktop")
        );
        assert_eq!(
            icon_path,
            data_home
                .join("icons")
                .join("hicolor")
                .join("scalable")
                .join("apps")
                .join("camdriver-gui.svg")
        );

        let desktop_contents = fs::read_to_string(&desktop_path).unwrap();
        let icon_contents = fs::read_to_string(&icon_path).unwrap();

        assert!(desktop_contents.contains("Exec=\"/opt/camdriver studio/camdriver-gui\"\n"));
        assert!(icon_contents.contains("<svg"));
        assert!(icon_contents.contains("#181B21"));
        assert!(icon_contents.contains("#3F80E0"));
        assert!(icon_contents.contains("#ECEFF4"));
        assert!(icon_contents.contains("#3DA87E"));

        fs::remove_dir_all(&data_home).unwrap();
    }
}
