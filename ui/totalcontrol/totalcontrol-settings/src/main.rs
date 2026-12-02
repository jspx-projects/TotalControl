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

const USAGE: &str = "\
totaldaemon-settings — TotalDaemon settings dialogs

USAGE:
    totaldaemon-settings [--page <page>]

PAGES:
    audio        device facts, clock, sample rate and the device switches
    midi         controllers, ports, protocol and assignments
    osc-classic  OSC 1.96 surface, ports and host
    osc-global   Global OSC surface, ports and host";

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
    if let Err(error) = app::run(page) {
        eprintln!("cannot open the settings dialog: {error}");
        std::process::exit(1);
    }
}
