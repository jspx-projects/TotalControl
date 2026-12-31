//! `totaldaemon-settings` — the TotalControl settings windows.
//!
//! The first launch serves every settings window and listens on the
//! single-instance socket.  A later launch sends `show all`, `show <page>`,
//! `toggle` or `hide` to the running process and exits.
//!
//! Audio talks to the running TotalControl; the OSC, MIDI, TotalControl
//! and Remote pages read and write TCS settings pages through the daemon
//! socket.

mod app;
mod controllers;
mod dialog;
mod engine;
mod instance;
mod model;
mod pitch_slider;
mod td;
mod theme;

const USAGE: &str = "\
totaldaemon-settings — TotalControl settings

USAGE:
    totaldaemon-settings [--all | --page <page> | --toggle]

PAGES:
    audio         device facts, clock, sample rate and the device switches
    osc           OSC 1.96 or Global OSC surface, ports and host
    midi          controllers, ports, protocol and assignments
    totalcontrol  startup sync, surround, audio performance and VU meters
    remote        Remote listener endpoint and port";

fn main() {
    let mut command = app::Command::ShowAll;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => command = app::Command::ShowAll,
            "--toggle" => command = app::Command::Toggle,
            "--page" | "--settings" => match args.next().as_deref().and_then(app::Page::parse) {
                Some(page) => command = app::Command::Show(page),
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
    if !instance::claim(command) {
        return;
    }
    if let Err(error) = app::run(command) {
        eprintln!("cannot open the settings windows: {error}");
        std::process::exit(1);
    }
}
