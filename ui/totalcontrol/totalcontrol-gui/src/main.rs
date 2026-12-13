//! `totalcontrol-gui` — Graphical RME interface controller.
//!
//! ```bash
//! cargo run -p totalcontrol-gui              # with real hardware
//! cargo run -p totalcontrol-gui -- --mock    # simulation (Fireface UCX)
//! cargo run -p totalcontrol-gui -- --mock-ucx # simulation (Fireface UCX)
//! cargo run -p totalcontrol-gui -- --mock-uc  # simulation (Fireface UC)
//! cargo run -p totalcontrol-gui -- --mock --osc   # + OSC 1.96 surface
//! cargo run -p totalcontrol-gui -- --mock --osc --osc-mode global  # + Global OSC
//! cargo run -p totalcontrol-gui -- --view mixer  # open straight on the Mixer page
//! cargo run -p totalcontrol-gui -- --fullscreen  # start fullscreen (F11 toggles)
//! cargo run -p totalcontrol-gui -- --mock-ucx --flyouts settings:input:0  # open a panel
//! cargo run -p totalcontrol-gui -- --build-id  # print the build identifier and exit
//! ```

mod audio_path_service;
mod audio_perf;
mod about;
mod app;
mod control_only;
mod controllers;
mod device_service;
mod host_settings;
mod icon;
mod layouts;
mod link_client;
mod mackie;
mod matrix;
mod midi;
mod osc;
mod osc_global;
mod osc_rme;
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

/// Inter (SIL OFL 1.1, see assets/fonts/Inter-LICENSE) replaces whatever
/// sans-serif the host system happens to default to — a plain-looking UI is
/// the single biggest thing separating this from a "finished" app, for very
/// little effort.
const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_ITALIC: &[u8] = include_bytes!("../assets/fonts/Inter-Italic.ttf");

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
    // `--mock` simulates a Fireface UCX; `--mock-uc` simulates the
    // reduced UC surface, so the gated UI can be used without the hardware.
    if args.iter().any(|a| a == "--mock-ucx") {
        std::env::set_var("TOTALCONTROL_MOCK_MODEL", "ucx");
    } else if args.iter().any(|a| a == "--mock-uc") {
        std::env::set_var("TOTALCONTROL_MOCK_MODEL", "uc");
    } else if args.iter().any(|a| a == "--mock-classic") {
        std::env::set_var("TOTALCONTROL_MOCK_MODEL", "classic");
    }
    let mock = args.iter().any(|a| a == "--mock")
        || args.iter().any(|a| a == "--mock-ucx")
        || args.iter().any(|a| a == "--mock-uc")
        || args.iter().any(|a| a == "--mock-classic");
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
    // `--connect [path|tcp://host:port]`: run as a TCS link client.
    // No path means the standard runtime socket (mock socket under
    // --mock).  Without the flag, a running TCS link socket selects
    // link mode automatically; the direct device path remains only
    // for machines with no TCS socket present.
    let default_link = std::env::var_os("XDG_RUNTIME_DIR").map(|base| {
        std::path::PathBuf::from(base)
            .join("totalcontrol")
            .join(if mock { "link-mock.sock" } else { "link.sock" })
    });
    let link_path: Option<String> = if args.iter().any(|a| a == "--connect") {
        let given = arg_value(&args, "--connect").filter(|v| !v.starts_with("--"));
        match given {
            Some(v) => Some(v),
            None => default_link.as_ref().map(|p| p.to_string_lossy().into_owned()),
        }
    } else if !mock {
        default_link
            .as_ref()
            .filter(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };
    // Screenshot/automation overrides.  These are applied after the saved
    // layout, so one launch can open exactly the panels a check needs.
    let start_scale = arg_value(&args, "--scale")
        .and_then(|v| v.parse::<f32>().ok())
        .map(|scale| scale.clamp(theme::SCALE_MIN, theme::SCALE_MAX));
    let start_out = arg_value(&args, "--select-out").and_then(|v| v.parse::<usize>().ok());
    let start_flyouts = arg_value(&args, "--flyouts");
    // Open the device sheet before the first frame, for screenshots.
    let start_device_panel = args.iter().any(|a| a == "--device-panel");
    let host_settings_path = host_settings::HostSettings::path();
    let saved_host = host_settings_path
        .as_ref()
        .map(|path| host_settings::HostSettings::load(path));
    // `gui.json` is a migration input only.  It still supplies the device
    // choice until the first host settings file exists.
    let legacy_prefs = prefs::path().map(|path| prefs::load(&path));
    let saved_size = Size::new(1280.0, 800.0);
    let (preferred_device, preferred_serial) = saved_host
        .as_ref()
        .and_then(|host| host.active())
        .map(|(_, unit)| {
            (
                app::DeviceKind::from_canonical_model(&unit.model),
                unit.serial.clone(),
            )
        })
        .unwrap_or_else(|| {
            (
                legacy_prefs
                    .as_ref()
                    .and_then(|prefs| prefs.device.as_deref())
                    .and_then(app::DeviceKind::from_label),
                legacy_prefs
                    .as_ref()
                    .and_then(|prefs| prefs.device_serial.clone()),
            )
        });
    let start_fullscreen = args.iter().any(|a| a == "--fullscreen");

    // `--hide` asks a running instance to hide its window and leaves.
    if args.iter().any(|a| a == "--hide") {
        tray::hide_request(mock);
        return Ok(());
    }
    // One TotalControl per session: a second launch asks the first to show its
    // window (it may be hidden in the tray) and leaves.
    if matches!(tray::claim(mock), tray::Instance::Secondary) {
        eprintln!("TotalControl is already running: asked it to show its window.");
        return Ok(());
    }
    // The tray icon (not for the simulation, which would put a second icon
    // beside the real one). `--minimized` starts hidden in it, and only when
    // there is one: a hidden window with no icon has no way back.
    if let Some(target) = &link_path {
        eprintln!("TotalControl GUI: link mode, connecting to {target}");
    }
    let tray_active = !mock
        && link_path.is_none()
        && tray::start(tray::Status {
            window_visible: true,
            dim: false,
        });
    let start_hidden = tray_active && args.iter().any(|a| a == "--minimized");

    // A daemon, not a plain application: the window is opened and closed by
    // the app. Hiding it in the tray means closing it while the process
    // lives on (winit cannot hide a window on Wayland, and an application
    // exits with its last window).
    iced::daemon(
        move || {
            let mut state = match link_path.clone() {
                Some(path) => app::new_with_link(path),
                None => app::new_with_device(
                    mock,
                    osc_config.clone(),
                    preferred_device,
                    preferred_serial.clone(),
                ),
            };
            // Restore the operational settings and the active unit's current
            // workspace (view, sidebar, rows, zoom, channel names, scene)
            // before the command line overrides any of it.
            // Link mode skips this whole block in slice 1: every step
            // writes the device or the host settings file.
            if state.link.is_none() {
            let settings = saved_host.clone().unwrap_or_else(|| {
                legacy_prefs
                    .as_ref()
                    .map(host_settings::from_legacy)
                    .unwrap_or_default()
            });
            app::apply_host_settings(&mut state, settings);
            state.host_settings_path = host_settings_path.clone();
            app::restore_startup_workspace(&mut state);
            app::save_host_settings_now(&mut state);
            app::apply_startup_sync(&mut state);
            app::adopt_active_master_members(&mut state);
            if !state.startup_compare_pending {
                if let Err(e) = app::apply_control_room_assignments(&mut state) {
                    log::debug!("Control Room assignments not restored: {e}");
                }
                app::sync_surround_bridge(&mut state);
                app::maybe_attach_audio_path_service(&mut state);
                app::restore_engine(&mut state);
                // Startup sync needs the direct handle: it drains the UCX
                // state stream and reads the unit before the mirror exists.
                // Move the handle to the service only once that is done.
                app::maybe_attach_device_service(&mut state);
            }
            }
            if let Some(view) = start_view {
                state.view = view;
            }
            if let Some(scale) = start_scale {
                state.ui_scale = scale;
            }
            if let Some(out) = start_out {
                let pairs = state.device.output_pair_count().max(1);
                state.sel_out = out.min(pairs - 1);
            }
            if let Some(spec) = start_flyouts.as_deref() {
                app::open_startup_flyouts(&mut state, spec);
            }
            if start_device_panel {
                state.show_device_panel = true;
                state.show_settings = false;
            }
            state.fullscreen = start_fullscreen || state.fullscreen;
            state.tray_active = tray_active;
            state.window_hidden = start_hidden;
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
            // First launch only (no saved zoom): ask the monitor's size to
            // pick a starting zoom.
            let task = if state.initial_zoom_pending {
                open.then(move |_| window::monitor_size(id))
                    .map(|size| app::Message::MonitorSize(size))
            } else {
                open.discard()
            };
            let scroll = iced::Task::perform(
                async {
                    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                },
                |_| app::Message::RestoreWorkspaceScroll,
            );
            (state, iced::Task::batch([task, scroll]))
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
    .default_font(Font::with_name("Inter"))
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
