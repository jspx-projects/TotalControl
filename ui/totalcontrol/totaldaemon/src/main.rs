//! TotalControl tray entry and popup.
//!
//! Starting the tray starts TotalControl (TCS).  TCS owns the device,
//! the live state and the Remote server, and always runs; with no unit it
//! waits.  This process is the desktop surface: a StatusNotifierItem that
//! shows the server state, lists every present unit, selects the served unit
//! and launches the settings application and the mixer GUI.
//!
//! One Fireface is served at a time.  Selecting a unit switches the running
//! server under its live listeners.  A unit that is present with an
//! incompatible driver is listed with a warning, not hidden.
//!
//! The popup is an iced window in this process.  The icon's menu and the
//! watcher send events; the popup owns the state and publishes it back.  A
//! second launch claims the single instance and asks the first to toggle the
//! popup.
//!
//! StatusNotifierItem through `ksni`, popup through iced; no other toolkit.

mod daemon;
mod events;
mod icons;
mod launcher;
mod popup;
mod tray;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use crate::events::Event;

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("totalcontrol-server.sock")
}

enum Instance {
    Primary,
    Secondary,
}

/// Claim the session's single tray instance.  A second launch connects to the
/// first one's socket, asks it to toggle the popup and reports `Secondary`.
/// A stale socket left by a crash refuses the connection and is taken over.
fn claim() -> Instance {
    if std::env::var_os("TOTALCONTROL_MULTIPLE_INSTANCES").is_some()
        || std::env::var_os("TOTALDAEMON_MULTIPLE_INSTANCES").is_some()
    {
        return Instance::Primary;
    }
    let path = socket_path();
    if let Ok(mut stream) = UnixStream::connect(&path) {
        let _ = stream.write_all(b"show\n");
        return Instance::Secondary;
    }
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(listener) => {
            std::thread::Builder::new()
                .name("totalcontrol-instance".into())
                .spawn(move || serve(listener))
                .ok();
            Instance::Primary
        }
        // Could not bind (read-only runtime directory): run without the
        // guarantee rather than not at all.
        Err(_) => Instance::Primary,
    }
}

fn serve(listener: UnixListener) {
    for stream in listener.incoming().flatten() {
        let mut line = String::new();
        if BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == "show" {
            events::send(Event::Show);
        }
    }
}

/// Start TCS once, then keep the popup true to the machine.
///
/// The tray starts the server at startup and on explicit user actions
/// (selecting a unit). It never restarts a server that exited: a killed
/// server stays dead until the user acts. The watcher only publishes
/// snapshots. A unit that is plugged in or removed and the Remote client
/// list are reflected without the user asking for a rescan.
///
/// The two-second poll is the fallback until a D-Bus state subscription
/// exists.  The listing is a sysfs read and the probe is one settings-socket
/// round trip.
fn supervise() {
    if let Err(error) = daemon::ensure_server() {
        eprintln!("{error}");
    } else if totalcontrol_core::tray_config::show_gui_enabled(
        &totalcontrol_core::tray_config::load(),
    ) && !launcher::mixer_running()
    {
        // Starting TotalControl shows the GUI, unless the user
        // turned it off in the tray (the persisted show choice). The
        // server supervisor spawns its own GUI child on adoption;
        // the GUI's single instance shows that window instead of a
        // second one, and this launch covers the no-adoption wait.
        let served_by = match daemon::probe() {
            daemon::Probe::Running(running) => Some(running.pid),
            daemon::Probe::NoDevice { pid, .. } | daemon::Probe::Mismatch { pid, .. } => {
                Some(pid)
            }
            daemon::Probe::Stopped => None,
        };
        launcher::open_mixer(served_by);
    }
    loop {
        events::send(Event::Snapshot(tray::Snapshot::now()));
        thread::sleep(Duration::from_secs(2));
    }
}

fn main() -> iced::Result {
    if matches!(claim(), Instance::Secondary) {
        return Ok(());
    }
    let initial = tray::Snapshot::now();
    let tray_active = tray::start(initial.clone());
    if !tray_active {
        // Without a StatusNotifierItem host the popup is the only surface:
        // open it so the daemon is still reachable.
        events::send(Event::Show);
    }
    thread::spawn(supervise);
    popup::run(initial, tray_active)
}
