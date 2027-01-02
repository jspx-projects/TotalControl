//! `totalcontrol-gui` — Graphical RME interface controller.
//!
//! ```bash
//! cargo run -p totalcontrol-gui              # TC client against TCS
//! cargo run -p totalcontrol-gui -- --connect tcp://host:7011  # remote TCS
//! cargo run -p totalcontrol-gui -- --view mixer  # open straight on the Mixer page
//! cargo run -p totalcontrol-gui -- --fullscreen  # start fullscreen (F11 toggles)
//! cargo run -p totalcontrol-gui -- --flyouts settings:input:0  # open a panel
//! cargo run -p totalcontrol-gui -- --build-id  # print the build identifier and exit
//! ```

mod audio_path_service;
mod audio_perf;
mod about;
mod app;
mod control_only;
/// The shared controller engine lives in core; this re-export keeps
/// the historical crate path for the surface code.
mod controllers {
    pub use totalcontrol_core::controllers::*;
}
mod device_service;
mod gui_config;
mod host_settings;
mod icon;
mod layouts;
mod tc_client;
mod mackie {
    pub use totalcontrol_core::controllers::mackie::*;
}
mod matrix;
mod midi;
mod osc;
mod osc_global;
mod osc_rme {
    pub use totalcontrol_core::controllers::osc_rme::*;
}
mod prefs;
mod scenes;
mod sidebar;
mod sync_dialog;
mod theme;
mod tray;
mod widgets;
mod workspaces;

use std::net::{IpAddr, Ipv4Addr};

use totalcontrol_core::RmeDevice;

use iced::window;
use iced::{Font, Size};

/// The bundled faces (below) replace whatever sans-serif the host
/// system happens to default to — a plain-looking UI is the single
/// biggest thing separating this from a "finished" app, for very
/// little effort. Inter (SIL OFL 1.1, see assets/fonts/Inter-LICENSE)
/// is the shaping fallback.
const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_ITALIC: &[u8] = include_bytes!("../assets/fonts/Inter-Italic.ttf");

/// Noto Sans Condensed (Apache-2.0, see assets/fonts/Noto-LICENSE) is
/// the mixer's text face: slightly narrower than Inter, so every
/// mixer label reads a little tighter without any layout change.
/// Inter stays embedded as the shaping fallback for glyphs the
/// condensed faces do not carry.
const NOTO_CONDENSED_REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSansCondensed-Regular.ttf");
const NOTO_CONDENSED_BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSansCondensed-Bold.ttf");

/// The application id, matching the basename of `totalcontrol.desktop`, so the
/// desktop environment associates the window with the app entry (icon
/// included) in the taskbar and the window list.
const APP_ID: &str = "totalcontrol";

/// The window icon, from the same decoded PNG the About dialog draws (see
/// `icon`). `None` on a decode error: a missing icon is cosmetic, not a
/// reason to fail the launch.
fn window_icon() -> Option<window::Icon> {
    let (width, height, pixels) = icon::rgba()?;
    window::icon::from_rgba(pixels, width, height).ok()
}

/// Value following a `--flag <value>` pair, if present.
fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// `--view quick|mixer|matrix`: the page the window opens on.  Mixer is
/// the default; the flag can still land directly on Quick or Matrix.
/// Unknown values fall back to the default.
fn parse_view(args: &[String]) -> Option<app::View> {
    match arg_value(args, "--view").as_deref() {
        Some("quick") => Some(app::View::Quick),
        Some("mixer") => Some(app::View::Mixer),
        Some("matrix") => Some(app::View::Matrix),
        Some(other) => {
            eprintln!("Unknown --view value {other:?} (use quick|mixer|matrix), starting on Mixer");
            None
        }
        None => None,
    }
}

fn main() -> iced::Result {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    // `--build-id` answers "which build is this?" without opening a window or
    // touching the single-instance lock, so it works while the app runs.
    if args.iter().any(|a| a == "--build-id") {
        println!("{}", about::BUILD_ID);
        return Ok(());
    }
    // The GUI is always a TC client. Simulation is served by TCS
    // itself (select the mock unit in the device picker); there is
    // no local --mock mode.
    let mock = false;
    // Control-only/DAW mode: the DAW owns the PCM device.  Keep TotalControl on
    // the ALSA control plane only; see docs/PIPEWIRE-PRO-AUDIO.md.
    if args.iter().any(|a| a == "--control-only") {
        std::env::set_var("TOTALCONTROL_NO_CAPTURE", "1");
    }

    // Opt-in OSC control surface — see osc.rs. Off unless `--osc` is
    // passed, so enabling it is always a deliberate choice. With a
    // loopback feedback address the socket stays on loopback.
    let osc_dialect = match arg_value(&args, "--osc-mode").as_deref() {
        Some("global") => osc::OscDialect::Global,
        Some("classic") | None => osc::OscDialect::Classic,
        Some(other) => {
            eprintln!("Unknown --osc-mode value {other:?} (use classic|global), using classic");
            osc::OscDialect::Classic
        }
    };
    let osc_config = args.iter().any(|a| a == "--osc").then(|| osc::OscConfig {
        recv_port: arg_value(&args, "--osc-port")
            .and_then(|v| v.parse().ok())
            .unwrap_or(7001),
        send_port: arg_value(&args, "--osc-send-port")
            .and_then(|v| v.parse().ok())
            .unwrap_or(9001),
        send_host: arg_value(&args, "--osc-host")
            .and_then(|v| v.parse::<IpAddr>().ok())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        dialect: osc_dialect,
    });

    let start_view = parse_view(&args);
    // `--connect [path|tcp://host:port]`: run as a TC client against
    // TCS. No path means the standard runtime socket. The GUI always
    // runs as a TC client; the bootstrap thread retries until TCS
    // answers.
    let default_link = std::env::var_os("XDG_RUNTIME_DIR").map(|base| {
        std::path::PathBuf::from(base)
            .join("totalcontrol")
            .join("link.sock")
    });
    let link_path: Option<String> = if args.iter().any(|a| a == "--connect") {
        let given = arg_value(&args, "--connect").filter(|v| !v.starts_with("--"));
        match given {
            Some(v) => Some(v),
            None => default_link.as_ref().map(|p| p.to_string_lossy().into_owned()),
        }
    } else {
        default_link
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    };
    // Screenshot/automation overrides.  These are applied after the saved
    // layout, so one launch can open exactly the panels a check needs.
    let start_out = arg_value(&args, "--select-out").and_then(|v| v.parse::<usize>().ok());
    let start_flyouts = arg_value(&args, "--flyouts");
    // Open the settings window's Audio Config tab before the first frame,
    // for screenshots (the successor of the retired device sheet).
    let start_device_panel = args.iter().any(|a| a == "--device-panel");
    let saved_size = Size::new(1280.0, 800.0);
    let start_fullscreen = args.iter().any(|a| a == "--fullscreen");

    // `--hide` asks a running instance to hide its window and leaves.
    if args.iter().any(|a| a == "--hide") {
        tray::hide_request(mock);
        return Ok(());
    }
    // One TotalControl per session: a second launch asks the first to show its
    // window (or hide it when `--minimized`) and leaves.
    let start_minimized = args.iter().any(|a| a == "--minimized");
    if matches!(
        tray::claim(mock, start_minimized),
        tray::Instance::Secondary
    ) {
        eprintln!("TotalControl is already running: asked it to show its window.");
        return Ok(());
    }
    // Launched by the server on this host (`--served-by <pid>`): this GUI
    // is the server's child and dies with it. A manually started GUI has
    // no served-by pid and lives as a pure client across server restarts.
    // The exit runs through the app's own disconnect path, which saves
    // the GUI state first; a watcher thread calling `process::exit`
    // would bypass that save.
    let served_by = arg_value(&args, "--served-by").is_some();
    // The tray icon (not for the simulation, which would put a second icon
    // beside the real one). `--minimized` starts hidden in it, and only when
    // there is one: a hidden window with no icon has no way back.
    if let Some(target) = &link_path {
        eprintln!("TotalControl GUI: TC client, connecting to {target}");
    }
    let tray_active = !mock
        && link_path.is_none()
        && tray::start(tray::Status {
            window_visible: true,
            dim: false,
        });
    // Starting hidden needs a way back: the tray icon, or the
    // supervisor-owned lifetime of a served-by GUI, whose window the
    // single-instance socket and the tray checkbox bring back.
    let start_hidden = start_minimized && (tray_active || served_by);

    // A daemon, not a plain application: the window is opened and closed by
    // the app. Hiding it in the tray means closing it while the process
    // lives on (winit cannot hide a window on Wayland, and an application
    // exits with its last window).
    iced::daemon(
        move || {
            let mut state = app::new_tc_client(
                link_path.clone().unwrap_or_else(|| "link.sock".to_string()),
            );
            // Open the window at the last active unit's saved geometry, so the
            // startup path never needs a programmatic resize (which Wayland
            // does not report back to iced). See `preload_startup_geometry`.
            app::preload_startup_geometry(&mut state);
            // The GUI is a TC client on every host.  TCS owns the
            // device and the host settings; nothing here opens a
            // device or writes them locally.
            if let Some(view) = start_view {
                state.view = view;
            }
            if let Some(out) = start_out {
                let pairs = state.device.output_pair_count().max(1);
                state.sel_out = out.min(pairs - 1);
            }
            if let Some(spec) = start_flyouts.as_deref() {
                app::open_startup_flyouts(&mut state, spec);
            }
            state.fullscreen = start_fullscreen || state.fullscreen;
            state.served_by = served_by;
            state.start_settings_audio = start_device_panel;
            state.tray_active = tray_active;
            state.window_hidden = start_hidden;
            // The boot window state is the shown state: persist it,
            // so the tray checkbox mirrors the window from the first
            // frame (a visible boot checks it, a minimized boot
            // unchecks it).
            app::persist_show_gui(!start_hidden);
            if start_hidden {
                return (state, iced::Task::none());
            }
            let size = state
                .window_size
                .map(|(w, h)| Size::new(w.max(app::MIN_WINDOW.0), h.max(app::MIN_WINDOW.1)))
                .unwrap_or(saved_size);
            let (id, open) = window::open(window_settings(
                size,
                start_fullscreen || state.fullscreen,
                state.window_position,
            ));
            state.window_id = Some(id);
            // Confirm the opened geometry from the compositor: it can
            // override the requested size at map time without delivering
            // a Resized event, which would leave the layout rendering a
            // stale size into the live window.
            let task = open.then(|_| {
                iced::Task::done(app::Message::ConfirmGeometry(None, 0))
            });
            let scroll = iced::Task::perform(
                async {
                    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                },
                |_| app::Message::RestoreWorkspaceScroll,
            );
            let mut tasks = vec![task, scroll];
            (state, iced::Task::batch(tasks))
        },
        app::update,
        app::view,
    )
    .title(app::title)
    // iced defaults to `Settings::antialiasing`, which selects MSAAx4 for
    // every canvas layer: the layer renders into a 4x multisampled surface
    // and resolves it again. This app draws the mixer with canvases, so that
    // multiplied the fill cost of every frame by ~5 on the integrated GPU and
    // starved the compositor. The canvas shapes are tessellated already; the
    // remaining edge softening is not worth a stuttering desktop.
    .antialiasing(false)
    .subscription(app::subscription)
    .theme(|_state: &app::TotalControl, _id: window::Id| iced::Theme::Dark)
    .font(INTER_REGULAR)
    .font(INTER_ITALIC)
    .font(NOTO_CONDENSED_REGULAR)
    .font(NOTO_CONDENSED_BOLD)
    .default_font(Font::with_name("Noto Sans Condensed"))
    .run()
}

/// The main window: `size` floored at the minimum, the app's icon and id.
pub fn window_settings(
    size: Size,
    fullscreen: bool,
    position: Option<(i32, i32)>,
) -> window::Settings {
    window::Settings {
        // The close button is handled by the app (`Message::CloseRequested`):
        // hide in the tray, or save and quit.
        exit_on_close_request: false,
        size,
        // See `app::MIN_WINDOW`.
        min_size: Some(Size::new(app::MIN_WINDOW.0, app::MIN_WINDOW.1)),
        fullscreen,
        position: position
            .map(|(x, y)| window::Position::Specific(iced::Point::new(x as f32, y as f32)))
            .unwrap_or_default(),
        icon: window_icon(),
        platform_specific: window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        // No enforced minimum — the adaptive scale (down to `SCALE_MIN`)
        // plus per-row horizontal scroll and the page's vertical scroll
        // handle small windows fine now, so a fixed 960×600 floor is just
        // an outdated restriction on shrinking.
        ..window::Settings::default()
    }
}

/// The separate settings window (GUI-SPEC §16.10). Like the mixer window
/// its close is handled by the app (`Message::WindowClosed`): closing it
/// leaves the mixer running. It opens at a size that fits the two-column
/// Audio Config page and shrinks freely. `position` is where the previous
/// settings window stood, when known: a bring-up recreates the window at
/// the same place (see `app::open_settings_window`).
pub fn settings_window_settings(size: Size, position: Option<(i32, i32)>) -> window::Settings {
    window::Settings {
        exit_on_close_request: false,
        // Asks to stand above the other windows (honoured on X11; a
        // no-op on native Wayland, where the recreate-on-bring-up in
        // `open_settings_window` carries the front).
        level: window::Level::AlwaysOnTop,
        size,
        position: position
            .map(|(x, y)| window::Position::Specific(iced::Point::new(x as f32, y as f32)))
            .unwrap_or_default(),
        min_size: Some(Size::new(560.0, 420.0)),
        icon: window_icon(),
        platform_specific: window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        ..window::Settings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::parse_view;
    use crate::app::View;

    fn args_with_view(value: &str) -> Vec<String> {
        vec!["totalcontrol-gui".into(), "--view".into(), value.into()]
    }

    #[test]
    fn view_flag_picks_the_starting_page() {
        assert_eq!(parse_view(&args_with_view("quick")), Some(View::Quick));
        assert_eq!(parse_view(&args_with_view("mixer")), Some(View::Mixer));
        assert_eq!(parse_view(&args_with_view("matrix")), Some(View::Matrix));
        assert_eq!(parse_view(&args_with_view("wat")), None);
    }

    #[test]
    fn view_flag_absent_starts_on_the_default() {
        assert_eq!(parse_view(&["totalcontrol-gui".into()]), None);
        assert_eq!(
            parse_view(&["totalcontrol-gui".into(), "--mock".into()]),
            None
        );
    }
}
