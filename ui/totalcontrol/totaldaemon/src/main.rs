//! TotalDaemon tray entry.
//!
//! The daemon and the mixer are separate things, and so are their tray
//! icons: TotalControl keeps its own mixer icon, and this one belongs to
//! TotalDaemon.  It is the daemon's desktop entry point — device selection,
//! daemon state and the device settings dialogs (Audio, MIDI, OSC Classic,
//! OSC Global).
//!
//! One Fireface is served at a time.  Selecting a unit stops the running
//! daemon, starts it on the chosen unit and waits until that unit answers.
//! A unit that is present with an incompatible driver is listed, not hidden.
//!
//! The dialogs are `totaldaemon-settings`: separate windows that stay open
//! until they are closed, and that talk to the running daemon.  The mixer is
//! not involved: opening a settings dialog never starts it, and TotalControl
//! keeps its own tray icon and menu.
//!
//! StatusNotifierItem only, no other toolkit.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::thread;

use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, Tray as TrayItem};

mod daemon;
use daemon::{Running, Selection, Unit};

/// The product-family mark, the same artwork TotalControl's tray wears.
/// The two entries are told apart by title and menu, not by a second
/// illustration while the family has one mark.
const ICON_PNGS: [&[u8]; 4] = [
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-16.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-22.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-32.png"),
    include_bytes!("../../totalcontrol-gui/assets/totalcontrol-tray-48.png"),
];

/// One daemon operation (start, switch or stop) at a time.
static BUSY: AtomicBool = AtomicBool::new(false);

/// The tray service handle, so a worker thread can publish a new state.
fn handle_cell() -> &'static OnceLock<ksni::blocking::Handle<Tray>> {
    static HANDLE: OnceLock<ksni::blocking::Handle<Tray>> = OnceLock::new();
    &HANDLE
}

#[derive(Debug, Clone, PartialEq)]
enum RunState {
    Stopped,
    Starting(String),
    Stopping,
    Running {
        model: String,
        serial: Option<String>,
        pid: u32,
    },
    Failed(String),
}

struct Tray {
    units: Vec<Unit>,
    selection: Selection,
    state: RunState,
}

impl Tray {
    fn new() -> Self {
        let selection = daemon::load_selection();
        let state = match daemon::probe() {
            Some(running) => RunState::Running {
                model: running.model,
                serial: running.serial,
                pid: running.pid,
            },
            None => RunState::Stopped,
        };
        Self {
            units: daemon::scan(),
            selection,
            state,
        }
    }

    /// The unit the user chose last, when it is still connected.
    fn selected_unit(&self) -> Option<&Unit> {
        let model = self.selection.model.as_deref()?;
        let serial = self.selection.serial.as_deref();
        self.units
            .iter()
            .find(|unit| unit.matches(model, serial))
    }

    fn busy(&self) -> bool {
        matches!(self.state, RunState::Starting(_) | RunState::Stopping)
    }

    fn status_label(&self) -> String {
        match &self.state {
            RunState::Stopped => "TotalDaemon — stopped".into(),
            RunState::Starting(model) => format!("TotalDaemon — starting {model}…"),
            RunState::Stopping => "TotalDaemon — stopping…".into(),
            RunState::Running { model, .. } => format!("TotalDaemon — {model}"),
            RunState::Failed(error) => format!("TotalDaemon — {error}"),
        }
    }

    fn is_served(&self, unit: &Unit) -> bool {
        match &self.state {
            RunState::Running { model, serial, .. } => unit.matches(
                model,
                serial.as_deref().filter(|serial| !serial.is_empty()),
            ),
            _ => false,
        }
    }

    /// Stop whatever runs, start the chosen unit and publish the result.
    fn choose(&mut self, model: &str, serial: &str) {
        if self.busy() || BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        self.selection = Selection {
            model: Some(model.into()),
            serial: Some(serial.into()),
        };
        self.state = RunState::Starting(model.into());
        let model = model.to_string();
        let serial = serial.to_string();
        let handle = handle_cell().get().cloned();
        thread::spawn(move || {
            let result = switch_to(&model, &serial);
            let state = match result {
                Ok(running) => {
                    let _ = daemon::save_selection(
                        &running.model,
                        running.serial.as_deref().unwrap_or(""),
                    );
                    RunState::Running {
                        model: running.model,
                        serial: running.serial,
                        pid: running.pid,
                    }
                }
                Err(error) => RunState::Failed(error),
            };
            if let Some(handle) = handle {
                handle.update(|tray| tray.state = state);
            }
            BUSY.store(false, Ordering::SeqCst);
        });
    }

    /// Start the last selected unit, or the first usable one when nothing
    /// was chosen yet.  A selected unit that is gone or incompatible is
    /// reported instead of silently serving a different unit.
    fn start(&mut self) {
        if let Some(unit) = self.selected_unit() {
            if !unit.compatible {
                self.state =
                    RunState::Failed("the selected unit's driver ABI does not serve this build".into());
                return;
            }
            let model = unit.name().to_string();
            let serial = unit.serial.clone();
            return self.choose(&model, &serial);
        }
        if self.selection.model.is_some() {
            self.state = RunState::Failed("the selected unit is not connected".into());
            return;
        }
        match self.units.iter().find(|unit| unit.compatible) {
            Some(unit) => {
                let model = unit.name().to_string();
                let serial = unit.serial.clone();
                self.choose(&model, &serial);
            }
            None => self.state = RunState::Failed("no compatible Fireface found".into()),
        }
    }

    fn stop(&mut self) {
        if self.busy() || BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        let pid = match &self.state {
            RunState::Running { pid, .. } => *pid,
            _ => {
                BUSY.store(false, Ordering::SeqCst);
                return;
            }
        };
        self.state = RunState::Stopping;
        let handle = handle_cell().get().cloned();
        thread::spawn(move || {
            let running = Running {
                model: String::new(),
                serial: None,
                pid,
            };
            let state = match daemon::stop(&running) {
                Ok(()) => RunState::Stopped,
                Err(error) => RunState::Failed(error),
            };
            if let Some(handle) = handle {
                handle.update(|tray| tray.state = state);
            }
            BUSY.store(false, Ordering::SeqCst);
        });
    }
}

/// Reach the same verified state from every path: a running daemon switches
/// its device under the live listeners, and a stopped one starts on the
/// chosen unit.  The Remote client's session and ports survive a switch.
fn switch_to(model: &str, serial: &str) -> Result<Running, String> {
    let unit = daemon::scan()
        .into_iter()
        .find(|unit| unit.matches(model, Some(serial)))
        .ok_or_else(|| format!("{model} is no longer connected"))?;
    if !unit.compatible {
        return Err("the driver ABI does not serve this build".into());
    }
    if let Some(running) = daemon::probe() {
        if unit.matches(
            &running.model,
            running.serial.as_deref().filter(|serial| !serial.is_empty()),
        ) {
            return Ok(running);
        }
        let switched = daemon::switch(daemon::model_arg(unit.model), Some(&unit.serial))?;
        let same_serial = unit.serial.is_empty()
            || switched.serial.as_deref() == Some(unit.serial.as_str());
        if switched.model != unit.name() || !same_serial {
            return Err(format!(
                "the daemon switched to {} instead of {}",
                switched.model,
                unit.name()
            ));
        }
        return Ok(switched);
    }
    daemon::start(&unit)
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
            description: self.status_label(),
        }
    }

    /// Left click opens the audio page.  The menu is the primary surface.
    fn activate(&mut self, _x: i32, _y: i32) {
        open(Some("audio"));
    }

    /// The menu is rebuilt on every open from the units that are present
    /// now and the daemon's own answer, so a unit that appeared or went
    /// offline is shown as it is.
    fn menu_about_to_show(&mut self) {
        if !BUSY.load(Ordering::SeqCst) {
            self.units = daemon::scan();
            self.state = match daemon::probe() {
                Some(running) => RunState::Running {
                    model: running.model,
                    serial: running.serial,
                    pid: running.pid,
                },
                None => RunState::Stopped,
            };
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut devices: Vec<MenuItem<Self>> = Vec::new();
        if self.units.is_empty() {
            devices.push(
                StandardItem {
                    label: "No Fireface found".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        for unit in &self.units {
            let model = unit.name().to_string();
            let serial = unit.serial.clone();
            devices.push(
                CheckmarkItem {
                    label: unit.label(),
                    enabled: unit.compatible && !self.busy(),
                    checked: self.is_served(unit),
                    activate: Box::new(move |tray: &mut Tray| tray.choose(&model, &serial)),
                    ..Default::default()
                }
                .into(),
            );
        }
        devices.push(MenuItem::Separator);
        devices.push(
            StandardItem {
                label: "Rescan".into(),
                enabled: !self.busy(),
                activate: Box::new(|tray: &mut Tray| tray.units = daemon::scan()),
                ..Default::default()
            }
            .into(),
        );

        let running = matches!(self.state, RunState::Running { .. });
        let start = StandardItem {
            label: "Start TotalDaemon".into(),
            enabled: !self.busy() && !running,
            activate: Box::new(|tray: &mut Tray| tray.start()),
            ..Default::default()
        };
        let stop = StandardItem {
            label: "Stop TotalDaemon".into(),
            enabled: !self.busy() && running,
            activate: Box::new(|tray: &mut Tray| tray.stop()),
            ..Default::default()
        };

        let settings = vec![
            item("Audio", |_| open(Some("audio"))),
            item("MIDI", |_| open(Some("midi"))),
            item("OSC (Classic)", |_| open(Some("osc-classic"))),
            item("OSC (Global)", |_| open(Some("osc-global"))),
        ];

        vec![
            StandardItem {
                label: self.status_label(),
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
            MenuItem::Separator,
            SubMenu {
                label: "Settings".into(),
                submenu: settings,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn item<F>(label: &str, activate: F) -> MenuItem<Tray>
where
    F: Fn(&mut Tray) + Send + Sync + 'static,
{
    StandardItem {
        label: label.into(),
        activate: Box::new(activate),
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

/// The settings binary: the same build directory as the tray when it is
/// there, so a development run opens this checkout's dialogs.
fn settings_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALDAEMON_SETTINGS") {
        return PathBuf::from(path);
    }
    if let Some(sibling) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("totaldaemon-settings")))
    {
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("totaldaemon-settings")
}

/// Open one settings dialog.  Each dialog is its own window and its own
/// process, and stays open until it is closed.
fn open(page: Option<&str>) {
    let mut child = Command::new(settings_exe());
    if let Some(page) = page {
        child.arg("--page").arg(page);
    }
    if let Err(error) = child.spawn() {
        eprintln!("cannot start the settings dialog: {error}");
    }
}

/// The sound-card nodes present now.  A unit that appears or disappears
/// changes this list, which is the cheap trigger for a rescan; the listing
/// is a directory read and does not open a device.
fn sound_nodes() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/dev/snd")
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Keep the menu true to the machine: a unit that is plugged in or removed,
/// and a daemon that starts or stops outside the tray, are reflected without
/// the user asking for a rescan.
fn watch() {
    let mut nodes = sound_nodes();
    let mut running: Option<(String, Option<String>, u32)> = daemon::probe().map(|r| {
        (r.model, r.serial, r.pid)
    });
    loop {
        thread::sleep(std::time::Duration::from_secs(2));
        if BUSY.load(Ordering::SeqCst) {
            continue;
        }
        let current = sound_nodes();
        let probe = daemon::probe();
        let key = probe
            .as_ref()
            .map(|r| (r.model.clone(), r.serial.clone(), r.pid));
        if current == nodes && key == running {
            continue;
        }
        nodes = current;
        running = key;
        let units = daemon::scan();
        let state = match probe {
            Some(running) => RunState::Running {
                model: running.model,
                serial: running.serial,
                pid: running.pid,
            },
            None => RunState::Stopped,
        };
        if let Some(handle) = handle_cell().get() {
            handle.update(|tray| {
                tray.units = units;
                tray.state = state;
            });
        }
    }
}

/// The tray's single-instance claim.
///
/// A second TotalDaemon would add a second tray icon and could start a second
/// daemon against the same unit.  The socket is the lock: a live listener
/// rejects a second instance, while a stale socket from an earlier crash is
/// reclaimed.
fn claim_instance(path: &Path) -> std::io::Result<UnixListener> {
    match UnixStream::connect(path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another TotalDaemon is already running",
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

fn instance_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(base.join("totalcontrol").join("totaldaemon.sock"))
}

fn main() {
    use ksni::blocking::TrayMethods;
    let _instance = match instance_path() {
        Some(path) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match claim_instance(&path) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("{error}");
                    return;
                }
            }
        }
        None => None,
    };
    let tray = Tray::new();
    let handle = match tray.spawn() {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("cannot start the TotalDaemon tray: {error}");
            std::process::exit(1);
        }
    };
    let _ = handle_cell().set(handle);
    thread::spawn(watch);
    loop {
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::{argb_network_order, claim_instance, decode, ICON_PNGS};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    fn test_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "totaldaemon-instance-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("test runtime directory");
        dir.join("totaldaemon.sock")
    }

    #[test]
    fn a_live_instance_is_not_replaced() {
        let path = test_socket("live");
        let live = UnixListener::bind(&path).expect("bind live socket");
        assert!(claim_instance(&path).is_err(), "a second instance was allowed");
        assert!(
            UnixStream::connect(&path).is_ok(),
            "the live instance lost its socket"
        );
        drop(live);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stale_instance_socket_is_reclaimed() {
        let path = test_socket("stale");
        {
            let _stale = UnixListener::bind(&path).expect("bind stale socket");
        }
        assert!(
            claim_instance(&path).is_ok(),
            "a stale instance socket was not reclaimed"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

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
