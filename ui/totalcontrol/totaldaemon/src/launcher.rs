//! Launching the settings application and the mixer GUI, plus the autostart
//! entry.
//!
//! These are desktop conveniences.  A failure is reported on stderr and never
//! changes the server: TCS keeps serving with no mixer GUI and no settings
//! window.

use std::path::PathBuf;
use std::process::Command;

/// Spawn a child and reap it on a thread. The tray never blocks on it,
/// and no child is left as a zombie when it exits.
fn spawn_and_reap(mut command: Command, what: &str) {
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("cannot start {what}: {error}"),
    }
}

/// The settings binary: this build directory first, then `PATH`.
pub fn settings_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALCONTROL_SETTINGS") {
        return PathBuf::from(path);
    }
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
    spawn_and_reap(child, "the settings application");
}

/// Toggle the settings windows: a second activation closes them.  The
/// running settings process owns the open windows, so it answers `toggle`.
pub fn toggle_settings() {
    spawn_and_reap(
        {
            let mut command = Command::new(settings_exe());
            command.arg("--toggle");
            command
        },
        "the settings application",
    );
}

/// The mixer binary: this build directory first, then `PATH`.
pub fn mixer_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALCONTROL_GUI") {
        return PathBuf::from(path);
    }
    for name in ["TotalControl-GUI", "totalcontrol-gui"] {
        if let Some(sibling) = sibling(name) {
            return sibling;
        }
    }
    PathBuf::from("TotalControl-GUI")
}

/// Ask the mixer to open.  Its single-instance socket shows the window when
/// it is already running. This is a manual launch: the GUI is a pure
/// client and does not start or stop the server. When a server is running,
/// `served_by` carries its pid so the shown GUI dies with that server,
/// exactly like the server-launched one; with no server it stays a pure
/// client and reconnects when one appears.
pub fn open_mixer(served_by: Option<u32>) {
    let mut command = Command::new(mixer_exe());
    if let Some(pid) = served_by {
        command.arg("--served-by").arg(pid.to_string());
    }
    spawn_and_reap(command, "TotalControl GUI");
}

/// Ask a running mixer GUI to hide its window. In link mode hiding closes
/// the window and the GUI exits; the tray checkbox then reads empty.
pub fn hide_mixer() {
    let mut command = Command::new(mixer_exe());
    command.arg("--hide");
    spawn_and_reap(command, "TotalControl GUI");
}

/// Hand a URL to the session's browser.  The About dialog's repository link
/// uses this, so the desktop decides which browser opens it.
pub fn open_url(url: &str) {
    let mut command = Command::new("xdg-open");
    command.arg(url);
    spawn_and_reap(command, "xdg-open");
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

/// The session autostart entry.  The current name is used first; the legacy
/// name is read and removed so an upgrade does not leave two entries.
fn autostart_dir() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join("autostart"))
}

fn autostart_path() -> Option<PathBuf> {
    autostart_dir().map(|dir| dir.join("totalcontrol-server.desktop"))
}

fn legacy_autostart_path() -> Option<PathBuf> {
    autostart_dir().map(|dir| dir.join("totaldaemon.desktop"))
}

/// Whether the session starts the tray.
pub fn autostart_enabled() -> bool {
    autostart_path().is_some_and(|path| path.exists())
        || legacy_autostart_path().is_some_and(|path| path.exists())
}

/// The autostart entry: starts the tray minimised, with no window.
fn autostart_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=TotalControl\n\
         Comment=TotalControl and tray, started minimised\n\
         Exec=\"{exe}\"\nIcon=totalcontrol-server\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Turns autostart minimised on or off.
pub fn set_autostart(on: bool) -> std::io::Result<()> {
    if !on {
        for path in [autostart_path(), legacy_autostart_path()] {
            if let Some(path) = path {
                match std::fs::remove_file(&path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error);
                    }
                    _ => {}
                }
            }
        }
        return Ok(());
    }
    let Some(path) = autostart_path() else {
        return Ok(());
    };
    if let Some(legacy) = legacy_autostart_path() {
        let _ = std::fs::remove_file(legacy);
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
        let entry = autostart_entry("/opt/my apps/totalcontrol-server");
        assert!(entry.contains("Exec=\"/opt/my apps/totalcontrol-server\""));
        assert!(entry.contains("Name=TotalControl"));
        assert!(entry.starts_with("[Desktop Entry]\n"));
    }
}
