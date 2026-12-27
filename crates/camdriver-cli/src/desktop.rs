//! Desktop entry and scalable icon installation for `camdriver-gui`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const DESKTOP_ENTRY_TEMPLATE: &str = include_str!("../../../contrib/camdriver-gui.desktop");
const DESKTOP_ICON_SVG: &str = include_str!("../../../contrib/camdriver-gui.svg");
const DAEMON_SERVICE_TEMPLATE: &str = include_str!("../../../contrib/camdriver-daemon.service");
const DESKTOP_FILE_NAME: &str = "camdriver-gui.desktop";
const ICON_FILE_NAME: &str = "camdriver-gui.svg";
const DAEMON_SERVICE_FILE_NAME: &str = "camdriver-daemon.service";
const DAEMON_BIN_NAME: &str = "camdriver";
const DEFAULT_EXEC: &str = "camdriver-gui";

/// Files written by [`install_service_files_to`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInstallPaths {
    pub camdriver_bin: PathBuf,
    pub gui_bin: Option<PathBuf>,
    pub service_unit: PathBuf,
}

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

fn resolve_config_home() -> Result<PathBuf, String> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg));
    }
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
    Ok(PathBuf::from(home).join(".config"))
}

fn resolve_local_bin_dir() -> Result<PathBuf, String> {
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME is not set".to_owned())?;
    Ok(PathBuf::from(home).join(".local").join("bin"))
}

fn select_gui_exec_path(local_bin_gui: Option<&Path>, sibling_gui: Option<&Path>) -> String {
    if let Some(path) = local_bin_gui.filter(|p| p.is_file()) {
        return path.to_string_lossy().into_owned();
    }
    if let Some(path) = sibling_gui.filter(|p| p.is_file()) {
        return path.to_string_lossy().into_owned();
    }
    DEFAULT_EXEC.to_owned()
}

fn resolve_gui_exec_path() -> String {
    let local_bin_gui = resolve_local_bin_dir()
        .ok()
        .map(|dir| dir.join(DEFAULT_EXEC));
    let sibling_gui = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(DEFAULT_EXEC)));
    select_gui_exec_path(local_bin_gui.as_deref(), sibling_gui.as_deref())
}

fn copy_executable(src: &Path, dst: &Path) -> Result<(), String> {
    let parent = dst
        .parent()
        .ok_or_else(|| format!("destination '{}' has no parent directory", dst.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("failed to create '{}': {err}", parent.display()))?;

    let tmp_name = format!(
        ".{}.tmp-{}",
        dst.file_name()
            .map_or("bin", |n| n.to_str().unwrap_or("bin")),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);
    fs::copy(src, &tmp_path).map_err(|err| {
        format!(
            "failed to copy '{}' to '{}': {err}",
            src.display(),
            tmp_path.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = fs::metadata(&tmp_path)
            .map_err(|err| format!("failed to stat '{}': {err}", tmp_path.display()))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&tmp_path, perms)
            .map_err(|err| format!("failed to chmod '{}': {err}", tmp_path.display()))?;
    }
    fs::rename(&tmp_path, dst).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to install '{}': {err}", dst.display())
    })?;
    Ok(())
}

/// Installs `camdriver`, optional `camdriver-gui`, and `camdriver-daemon.service` into
/// isolated target directories.
pub fn install_service_files_to(
    bin_dir: &Path,
    config_home: &Path,
    camdriver_src: &Path,
    gui_src: Option<&Path>,
) -> Result<ServiceInstallPaths, String> {
    fs::create_dir_all(bin_dir)
        .map_err(|err| format!("failed to create '{}': {err}", bin_dir.display()))?;
    let unit_dir = config_home.join("systemd").join("user");
    fs::create_dir_all(&unit_dir)
        .map_err(|err| format!("failed to create '{}': {err}", unit_dir.display()))?;

    let camdriver_bin = bin_dir.join(DAEMON_BIN_NAME);
    copy_executable(camdriver_src, &camdriver_bin)?;

    let gui_bin = if let Some(src) = gui_src.filter(|p| p.is_file()) {
        let dst = bin_dir.join(DEFAULT_EXEC);
        copy_executable(src, &dst)?;
        Some(dst)
    } else {
        None
    };

    let service_unit = unit_dir.join(DAEMON_SERVICE_FILE_NAME);
    fs::write(&service_unit, DAEMON_SERVICE_TEMPLATE)
        .map_err(|err| format!("failed to write '{}': {err}", service_unit.display()))?;

    Ok(ServiceInstallPaths {
        camdriver_bin,
        gui_bin,
        service_unit,
    })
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

/// Installs binaries to `~/.local/bin` and the systemd user unit for `camdriver daemon`.
pub fn cmd_install_service() -> Result<(), Box<dyn std::error::Error>> {
    let bin_dir = resolve_local_bin_dir()?;
    let config_home = resolve_config_home()?;
    let current_exe = env::current_exe()?;
    let sibling_gui = current_exe.parent().map(|dir| dir.join(DEFAULT_EXEC));
    let installed = install_service_files_to(
        &bin_dir,
        &config_home,
        &current_exe,
        sibling_gui.as_deref(),
    )?;

    println!("Installed binary       : {}", installed.camdriver_bin.display());
    if let Some(gui) = installed.gui_bin {
        println!("Installed GUI binary   : {}", gui.display());
    }
    println!("Installed service unit : {}", installed.service_unit.display());
    println!(
        "\nEnable and start with:\n  systemctl --user daemon-reload && systemctl --user enable --now {DAEMON_SERVICE_FILE_NAME}"
    );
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

    #[test]
    fn installs_service_binaries_and_unit_to_isolated_dirs() {
        let root = unique_temp_dir("service");
        let src_dir = root.join("src");
        let bin_dir = root.join("bin");
        let config_home = root.join("config");
        fs::create_dir_all(&src_dir).unwrap();

        let cli_src = src_dir.join("camdriver");
        let gui_src = src_dir.join("camdriver-gui");
        fs::write(&cli_src, b"cli-binary").unwrap();
        fs::write(&gui_src, b"gui-binary").unwrap();

        let installed =
            install_service_files_to(&bin_dir, &config_home, &cli_src, Some(&gui_src)).unwrap();

        assert_eq!(installed.camdriver_bin, bin_dir.join("camdriver"));
        assert_eq!(installed.gui_bin, Some(bin_dir.join("camdriver-gui")));
        assert_eq!(
            installed.service_unit,
            config_home
                .join("systemd")
                .join("user")
                .join("camdriver-daemon.service")
        );
        assert_eq!(fs::read(&installed.camdriver_bin).unwrap(), b"cli-binary");
        assert_eq!(
            fs::read(installed.gui_bin.as_ref().unwrap()).unwrap(),
            b"gui-binary"
        );
        let unit = fs::read_to_string(&installed.service_unit).unwrap();
        assert!(unit.contains("ExecStart=%h/.local/bin/camdriver daemon"));
        assert!(unit.contains("WantedBy=default.target"));

        // Verify local_bin_gui takes precedence over sibling_gui for install-desktop.
        let sibling_gui = src_dir.join("sibling-gui");
        fs::write(&sibling_gui, b"sibling").unwrap();
        assert_eq!(
            select_gui_exec_path(Some(&installed.gui_bin.unwrap()), Some(&sibling_gui)),
            bin_dir.join("camdriver-gui").to_string_lossy()
        );
        assert_eq!(
            select_gui_exec_path(Some(&root.join("missing")), Some(&sibling_gui)),
            sibling_gui.to_string_lossy()
        );
        assert_eq!(
            select_gui_exec_path(Some(&root.join("missing")), None),
            "camdriver-gui"
        );

        fs::remove_dir_all(&root).unwrap();
    }
}
