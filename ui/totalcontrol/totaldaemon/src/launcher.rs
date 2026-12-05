//! Launching the settings application and the mixer GUI, plus the autostart
//! entry.
//!
//! These are desktop conveniences.  A failure is reported on stderr and never
//! changes the daemon: the host keeps serving with no mixer GUI and no
//! settings window.

use std::path::PathBuf;
use std::process::Command;

/// The settings binary: this build directory first, then `PATH`.
pub fn settings_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALDAEMON_SETTINGS") {
        return PathBuf::from(path);
    }
    if let Some(sibling) = sibling("totaldaemon-settings") {
        return sibling;
    }
    PathBuf::from("totaldaemon-settings")
}

/// Open the tabbed settings window, or one page in its own window.
pub fn open_settings(page: Option<&str>) {
    let mut child = Command::new(settings_exe());
    match page {
        Some(page) => {
            child.arg("--page").arg(page);
        }
        None => {
            child.arg("--all");
        }
    }
    if let Err(error) = child.spawn() {
        eprintln!("cannot start the settings application: {error}");
    }
}

/// The mixer binary: this build directory first, then `PATH`.
pub fn mixer_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALCONTROL_GUI") {
        return PathBuf::from(path);
    }
    if let Some(sibling) = sibling("totalcontrol-gui") {
        return sibling;
    }
    PathBuf::from("totalcontrol-gui")
}

/// Ask the mixer to open.  Its single-instance socket shows the window when
/// it is already running.
pub fn open_mixer() {
    if let Err(error) = Command::new(mixer_exe()).spawn() {
        eprintln!("cannot start TotalControl: {error}");
    }
}

/// Whether TotalControl's single-instance socket accepts a connection.
pub fn mixer_running() -> bool {
    let Some(base) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return false;
    };
    std::os::unix::net::UnixStream::connect(PathBuf::from(base).join("totalcontrol.sock"))
        .is_ok()
}

fn sibling(name: &str) -> Option<PathBuf> {
    let path = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))?;
    path.is_file().then_some(path)
}

fn autostart_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join("autostart").join("totaldaemon.desktop"))
}

/// Whether the session starts the tray.
pub fn autostart_enabled() -> bool {
    autostart_path().is_some_and(|path| path.exists())
}

/// The autostart entry: starts the tray, which opens no window.
fn autostart_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=TotalDaemon\n\
         Comment=RME Fireface host, kept in the tray\n\
         Exec=\"{exe}\"\nIcon=totaldaemon\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Turns starting with the session on or off.
pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let Some(path) = autostart_path() else {
        return Ok(());
    };
    if !on {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, autostart_entry(&exe.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::autostart_entry;

    #[test]
    fn the_autostart_entry_starts_the_tray_and_quotes_the_path() {
        let entry = autostart_entry("/opt/my apps/totaldaemon");
        assert!(entry.contains("Exec=\"/opt/my apps/totaldaemon\""));
        assert!(entry.starts_with("[Desktop Entry]\n"));
    }
}
