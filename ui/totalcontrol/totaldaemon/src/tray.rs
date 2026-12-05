//! The TotalDaemon StatusNotifierItem.
//!
//! The icon is the daemon's desktop entry point.  It shows the daemon state,
//! lists every connected unit and sends every action to the popup through the
//! event channel.  The standard DBusMenu stays for a host that opens a menu
//! instead of calling `Activate`, and for right click.

use std::path::PathBuf;
use std::sync::OnceLock;

use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, Tray as TrayItem};

use crate::daemon::{self, RunState, Selection, Unit};
use crate::events::{self, Event};
use crate::launcher;

/// The product-family mark, the same artwork TotalControl's tray wears.
/// The two entries are told apart by title and menu, not by a second
/// illustration while the family has one mark.
const ICON_PNGS: [&[u8]; 4] = [
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-16.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-22.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-32.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-48.png"),
];

/// One view of the machine, shared by the icon and the popup.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub units: Vec<Unit>,
    pub selection: Selection,
    pub state: RunState,
    pub mixer_running: bool,
    pub autostart: bool,
}

impl Snapshot {
    /// Read the devices, the daemon and the desktop state now.
    pub fn now() -> Self {
        Self {
            units: daemon::scan(),
            selection: daemon::load_selection(),
            state: RunState::from_probe(daemon::probe()),
            mixer_running: launcher::mixer_running(),
            autostart: launcher::autostart_enabled(),
        }
    }

    fn served(&self, unit: &Unit) -> bool {
        match self.state.served() {
            Some((model, serial)) => {
                unit.matches(model, serial.filter(|serial| !serial.is_empty()))
            }
            None => false,
        }
    }
}

struct Tray {
    snapshot: Snapshot,
}

fn handle_cell() -> &'static OnceLock<ksni::blocking::Handle<Tray>> {
    static HANDLE: OnceLock<ksni::blocking::Handle<Tray>> = OnceLock::new();
    &HANDLE
}

/// Replace the menu's view.  Cheap when nothing changed: the caller may call
/// it after every message.
pub fn publish(snapshot: Snapshot) {
    if let Some(handle) = handle_cell().get() {
        handle.update(|tray| tray.snapshot = snapshot);
    }
}

/// Put the icon in the notification area.  `false` when no host answers.
pub fn start(snapshot: Snapshot) -> bool {
    use ksni::blocking::TrayMethods;
    match (Tray { snapshot }).spawn() {
        Ok(handle) => {
            let _ = handle_cell().set(handle);
            true
        }
        Err(error) => {
            eprintln!("no StatusNotifierItem host ({error})");
            false
        }
    }
}

impl TrayItem for Tray {
    fn id(&self) -> String {
        "totaldaemon".into()
    }

    fn title(&self) -> String {
        "TotalDaemon".into()
    }

    fn icon_name(&self) -> String {
        "totaldaemon".into()
    }

    /// Plasma loads a named icon through `IconThemePath` before the system
    /// theme, so the daemon mark resolves in development and installed
    /// builds without a system icon-theme update.
    fn icon_theme_path(&self) -> String {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join("totaldaemon").join("tray-icons");
        if std::fs::create_dir_all(&dir).is_err() {
            return String::new();
        }
        if std::fs::write(dir.join("totaldaemon.png"), ICON_PNGS[3]).is_err() {
            return String::new();
        }
        dir.to_string_lossy().into_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        ICON_PNGS
            .iter()
            .filter_map(|png| decode(png))
            .map(|(width, height, rgba)| ksni::Icon {
                width: width as i32,
                height: height as i32,
                data: argb_network_order(&rgba),
            })
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: String::new(),
            icon_pixmap: self.icon_pixmap(),
            title: "TotalDaemon".into(),
            description: self.snapshot.state.status_line(),
        }
    }

    /// Left click toggles the popup.  The coordinates place it on X11; a
    /// Wayland compositor ignores them.
    fn activate(&mut self, x: i32, y: i32) {
        events::send(Event::Toggle { x, y });
    }

    /// Refresh before the host builds the menu.  The popup receives the same
    /// snapshot, so a unit that appeared or went offline is shown as it is.
    fn menu_about_to_show(&mut self) {
        let snapshot = Snapshot::now();
        self.snapshot = snapshot.clone();
        events::send(Event::Snapshot(snapshot));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut devices: Vec<MenuItem<Self>> = Vec::new();
        if self.snapshot.units.is_empty() {
            devices.push(
                StandardItem {
                    label: "No Fireface found".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        for unit in &self.snapshot.units {
            let model = unit.name().to_string();
            let serial = unit.serial.clone();
            devices.push(
                CheckmarkItem {
                    label: unit.label(),
                    enabled: unit.compatible && !self.snapshot.state.busy(),
                    checked: self.snapshot.served(unit),
                    activate: Box::new(move |_| {
                        events::send(Event::Choose {
                            model: model.clone(),
                            serial: serial.clone(),
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        devices.push(MenuItem::Separator);
        devices.push(
            StandardItem {
                label: "Rescan".into(),
                enabled: !self.snapshot.state.busy(),
                activate: Box::new(|_| events::send(Event::Refresh)),
                ..Default::default()
            }
            .into(),
        );

        let busy = self.snapshot.state.busy();
        let running = self.snapshot.state.pid().is_some();
        let start = StandardItem {
            label: "Start TotalDaemon".into(),
            enabled: !busy && !running,
            activate: Box::new(|_| events::send(Event::Start)),
            ..Default::default()
        };
        let stop = StandardItem {
            label: "Stop TotalDaemon".into(),
            enabled: !busy && running,
            activate: Box::new(|_| events::send(Event::Stop)),
            ..Default::default()
        };

        let settings = vec![
            all_settings_item(),
            settings_item("Audio Config", "audio"),
            settings_item("OSC", "osc"),
            settings_item("MIDI", "midi"),
            settings_item("TotalControl", "totalcontrol"),
            settings_item("Remote", "remote"),
        ];

        vec![
            StandardItem {
                label: self.snapshot.state.status_line(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: "Devices".into(),
                submenu: devices,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            start.into(),
            stop.into(),
            StandardItem {
                label: "Open TotalControl".into(),
                activate: Box::new(|_| events::send(Event::OpenMixer)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            SubMenu {
                label: "Settings".into(),
                submenu: settings,
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Start with session".into(),
                checked: self.snapshot.autostart,
                activate: Box::new(|_| events::send(Event::ToggleAutostart)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|_| events::send(Event::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn settings_item(label: &str, page: &str) -> MenuItem<Tray> {
    let page = page.to_string();
    StandardItem {
        label: label.into(),
        activate: Box::new(move |_| {
            events::send(Event::OpenSettings(Some(page.clone())));
        }),
        ..Default::default()
    }
    .into()
}

fn all_settings_item() -> MenuItem<Tray> {
    StandardItem {
        label: "All Settings".into(),
        activate: Box::new(|_| events::send(Event::OpenSettings(None))),
        ..Default::default()
    }
    .into()
}

/// PNG to RGBA8 plus dimensions; a size that cannot be decoded is skipped.
fn decode(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let decoder = png::Decoder::new(png);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((info.width, info.height, buf))
}

/// RGBA8 to the ARGB32, network byte order (bytes A, R, G, B) that the
/// StatusNotifierItem icon format wants.
fn argb_network_order(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|p| [p[3], p[0], p[1], p[2]])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{argb_network_order, decode, ICON_PNGS};

    /// Every panel size must decode: a skipped size makes the icon disappear
    /// at the scale the panel happens to ask for.
    #[test]
    fn all_tray_sizes_decode() {
        let sizes: Vec<u32> = ICON_PNGS
            .iter()
            .map(|png| decode(png).expect("the packaged tray PNG must decode").0)
            .collect();
        assert_eq!(sizes, vec![16, 22, 32, 48]);
    }

    /// StatusNotifierItem wants ARGB32 in network byte order, not RGBA.
    #[test]
    fn pixels_are_converted_to_argb() {
        let rgba = [0x11, 0x22, 0x33, 0x44];
        assert_eq!(argb_network_order(&rgba), vec![0x44, 0x11, 0x22, 0x33]);
    }
}
