//! `totaldaemon-settings` — the interim TotalDaemon settings dialogs.
//!
//! One window, one page, opened by the TotalDaemon tray and closed
//! explicitly.  The tray passes `--page audio|midi|osc-classic|osc-global`.
//! These pages expose what the daemon can already read and write; the shared
//! TotalDaemon settings model replaces them.
//! Audio talks to the running daemon; MIDI and OSC edit the shared host
//! settings document.

mod app;
mod controllers;
mod dialog;
mod model;
mod td;
mod theme;

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

const USAGE: &str = "\
totaldaemon-settings — TotalDaemon settings dialogs

USAGE:
    totaldaemon-settings [--page <page>]

PAGES:
    audio        device facts, clock, sample rate and the device switches
    midi         controllers, ports, protocol and assignments
    osc-classic  OSC 1.96 surface, ports and host
    osc-global   Global OSC surface, ports and host";

/// Claim one settings window for this page.
///
/// The tray can be clicked repeatedly; a second Audio window would query and
/// write the same daemon while the first is open.  The page socket is the
/// claim: a live window wins, a stale socket from a crash is reclaimed.
fn claim_page(path: &Path) -> std::io::Result<UnixListener> {
    match UnixStream::connect(path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "this settings page is already open",
            ));
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::ConnectionRefused
                || error.kind() == std::io::ErrorKind::NotFound =>
        {
            let _ = std::fs::remove_file(path);
        }
        Err(error) => return Err(error),
    }
    UnixListener::bind(path)
}

fn page_path(page: app::Page) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(
        base.join("totalcontrol")
            .join(format!("settings-{}.sock", page.key())),
    )
}

fn main() {
    let mut page = app::Page::Audio;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--page" | "--settings" => match args.next().as_deref().and_then(app::Page::parse) {
                Some(parsed) => page = parsed,
                None => {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                }
            },
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            other => {
                eprintln!("unknown argument {other:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let _instance = match page_path(page) {
        Some(path) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match claim_page(&path) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("{error}");
                    return;
                }
            }
        }
        None => None,
    };
    if let Err(error) = app::run(page) {
        eprintln!("cannot open the settings dialog: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::claim_page;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    fn test_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "totaldaemon-settings-instance-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("test runtime directory");
        dir.join("settings.sock")
    }

    #[test]
    fn a_live_settings_window_is_not_replaced() {
        let path = test_socket("live");
        let live = UnixListener::bind(&path).expect("bind live socket");
        assert!(claim_page(&path).is_err(), "a second window was allowed");
        assert!(
            UnixStream::connect(&path).is_ok(),
            "the live window lost its socket"
        );
        drop(live);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stale_settings_window_socket_is_reclaimed() {
        let path = test_socket("stale");
        {
            let _stale = UnixListener::bind(&path).expect("bind stale socket");
        }
        assert!(
            claim_page(&path).is_ok(),
            "a stale window socket was not reclaimed"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
