//! Device discovery and TotalControl control for the tray.
//!
//! The policy is one Fireface at a time.  The tray owns TCS: it starts one
//! server for every present unit, and that server waits while no unit is
//! held.  Selecting a unit switches the running server to it.  The selection
//! is stored per user, so the next start offers the same unit.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

use totalcontrol_core::babyface_classic::BabyfaceClassic;
use totalcontrol_core::fireface::device::{DeviceInfo, Model};
use totalcontrol_core::fireface::packed_device::PackedFireface;
use totalcontrol_core::profile::ProfileId;

/// The tray configuration: the last served unit and the Remote port.
pub use totalcontrol_core::tray_config::Config as Selection;

/// One discovered unit, as the menu needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    /// The canonical model name (`Model::name` for UC/UCX, the profile's
    /// `model_name` otherwise): the string the server reports as served.
    pub name: String,
    /// The `--model` switch argument naming this unit's class
    /// (`uc`/`ucx`/`babyface-classic`/`babyface-pro`/`packed`).
    pub switch_arg: &'static str,
    pub serial: String,
    /// The driver ABI serves this build.
    pub compatible: bool,
}

impl Unit {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `Fireface UCX (serial)`, with the driver warning when unusable.  The
    /// serial is the stable identity; the card index changes across
    /// reconnects.
    pub fn label(&self) -> String {
        let base = if self.serial.is_empty() {
            self.name().to_string()
        } else {
            format!("{} ({})", self.name(), self.serial)
        };
        if self.compatible {
            base
        } else {
            format!("{base} — driver ABI mismatch")
        }
    }

    pub fn matches(&self, model: &str, serial: Option<&str>) -> bool {
        self.name() == model && serial.is_none_or(|serial| serial == self.serial)
    }
}

/// Every hwdep-visible unit, compatible or not: the UC/UCX funnel first,
/// then the Babyface pair, then every packed profile.  The three sources
/// are disjoint by USB product id; a `(name, serial)` already listed is
/// not listed twice (an empty serial is not an identity, so it never
/// deduplicates).
pub fn scan() -> Vec<Unit> {
    let mut units: Vec<Unit> = totalcontrol_core::fireface::device::Fireface::enumerate_all()
        .into_iter()
        .map(|info: DeviceInfo| {
            let compatible = info.abi_compatible();
            Unit {
                name: info.model.name().to_string(),
                switch_arg: model_arg(info.model),
                serial: info.serial,
                compatible,
            }
        })
        .collect();
    let mut push = |unit: Unit, units: &mut Vec<Unit>| {
        let duplicate = !unit.serial.is_empty()
            && units
                .iter()
                .any(|seen| seen.name == unit.name && seen.serial == unit.serial);
        if !duplicate {
            units.push(unit);
        }
    };
    for (name, switch_arg, entries) in [
        (
            totalcontrol_core::profiles::profile(ProfileId::BabyfaceClassic)
                .model_name
                .to_string(),
            "babyface-classic",
            BabyfaceClassic::discover_all(),
        ),
        (
            totalcontrol_core::profiles::profile(ProfileId::BabyfacePro)
                .model_name
                .to_string(),
            "babyface-pro",
            BabyfaceClassic::discover_pro_all(),
        ),
    ] {
        for (_, serial, compatible) in entries {
            push(
                Unit {
                    name: name.clone(),
                    switch_arg,
                    serial,
                    compatible,
                },
                &mut units,
            );
        }
    }
    for (_, profile_id, serial, compatible) in PackedFireface::discover_all() {
        push(
            Unit {
                name: totalcontrol_core::profiles::profile(profile_id)
                    .model_name
                    .to_string(),
                switch_arg: "packed",
                serial,
                compatible,
            },
            &mut units,
        );
    }
    units
}

/// The daemon's argument for a UC/UCX model.
pub fn model_arg(model: Model) -> &'static str {
    match model {
        Model::Uc => "uc",
        Model::Ucx => "ucx",
    }
}

/// What the running daemon reports about its Remote listener.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteInfo {
    pub endpoint: String,
    pub clients: Vec<String>,
}

/// What the running daemon reports about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub model: String,
    pub serial: Option<String>,
    pub pid: u32,
    pub remote: RemoteInfo,
    /// A post-write difference the server still reports.
    pub sync_error: Option<String>,
    /// The server is a mock.  A mock never owns the hardware settings socket,
    /// so this is a defensive marker rather than a normal state.
    pub simulated: bool,
}

/// One group of decoded startup differences.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MismatchGroup {
    pub id: String,
    pub label: String,
    pub items: Vec<String>,
}

/// A pending startup question the tray presents.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mismatch {
    pub model: String,
    pub serial: Option<String>,
    pub unit: String,
    pub groups: Vec<MismatchGroup>,
    pub error: Option<String>,
    /// The chosen answer is being applied; the buttons are disabled.
    pub applying: bool,
}

impl Mismatch {
    /// The differences in the order the daemon sent them.
    pub fn items(&self) -> Vec<&str> {
        self.groups
            .iter()
            .flat_map(|group| group.items.iter().map(String::as_str))
            .collect()
    }
}

/// The daemon's answer on the settings socket.
#[derive(Debug, Clone, PartialEq)]
pub enum Probe {
    /// Nothing answers the settings socket.
    Stopped,
    /// The daemon answers but serves no unit.
    NoDevice {
        pid: u32,
        error: String,
        remote: RemoteInfo,
    },
    /// The daemon holds a unit for a startup comparison and waits for a
    /// choice.  It is not advertised.
    Mismatch {
        pid: u32,
        pending: Mismatch,
        remote: RemoteInfo,
    },
    /// The daemon answers and serves a unit.
    Running(Running),
}

/// What the tray and the popup show.
#[derive(Debug, Clone, PartialEq)]
pub enum RunState {
    Stopped,
    Starting(String),
    Running(Running),
    Mismatch {
        pid: u32,
        pending: Mismatch,
        remote: RemoteInfo,
    },
    NoDevice {
        pid: u32,
        error: String,
        remote: RemoteInfo,
    },
    Failed(String),
}

impl RunState {
    pub fn from_probe(probe: Probe) -> Self {
        match probe {
            Probe::Stopped => Self::Stopped,
            Probe::NoDevice {
                pid,
                error,
                remote,
            } => Self::NoDevice {
                pid,
                error,
                remote,
            },
            Probe::Mismatch {
                pid,
                pending,
                remote,
            } => Self::Mismatch {
                pid,
                pending,
                remote,
            },
            Probe::Running(running) => Self::Running(running),
        }
    }

    /// The pending startup question, when one is shown.
    pub fn mismatch(&self) -> Option<&Mismatch> {
        match self {
            Self::Mismatch { pending, .. } => Some(pending),
            _ => None,
        }
    }

    /// A start or switch is in progress.
    pub fn busy(&self) -> bool {
        matches!(self, Self::Starting(_))
    }

    /// The state word: what the server serves, not how it got there.
    pub fn title(&self) -> String {
        match self {
            Self::Running(_) => "Connected".into(),
            Self::Mismatch { .. } => "Startup mismatch".into(),
            _ => "Disconnected".into(),
        }
    }

    /// The served unit's model and serial, the second line under the state.
    pub fn identity(&self) -> Option<String> {
        match self {
            Self::Running(running) => Some(match running.serial.as_deref() {
                Some(serial) if !serial.is_empty() => {
                    format!("{} ({serial})", running.model)
                }
                _ => running.model.clone(),
            }),
            _ => None,
        }
    }

    /// The reason under the state word when nothing is served.
    pub fn detail(&self) -> String {
        match self {
            Self::Stopped => "Starting TotalControl…".into(),
            Self::Starting(model) => format!("Starting {model}…"),
            Self::Running(_) => String::new(),
            Self::Mismatch { pending, .. } => pending
                .error
                .clone()
                .unwrap_or_else(|| format!("Choose how to reconcile {}", pending.model)),
            Self::NoDevice { error, .. } => {
                if error.contains("no device") {
                    "No device detected".into()
                } else {
                    error.clone()
                }
            }
            Self::Failed(error) => error.clone(),
        }
    }

    /// A post-write difference the server still reports.
    pub fn sync_warning(&self) -> Option<&str> {
        match self {
            Self::Running(running) => running.sync_error.as_deref(),
            _ => None,
        }
    }

    /// The state word, then the identity or the reason, on one line.
    pub fn status_line(&self) -> String {
        if let Some(identity) = self.identity() {
            return format!("{} — {identity}", self.title());
        }
        let detail = self.detail();
        if detail.is_empty() {
            self.title()
        } else {
            format!("{} — {detail}", self.title())
        }
    }

    /// The Remote endpoint and its connected clients.
    pub fn remote(&self) -> RemoteInfo {
        match self {
            Self::Running(running) => running.remote.clone(),
            Self::Mismatch { remote, .. } => remote.clone(),
            Self::NoDevice { remote, .. } => remote.clone(),
            _ => RemoteInfo {
                endpoint: remote_endpoint(),
                clients: Vec::new(),
            },
        }
    }

    /// The served unit's model and serial.
    pub fn served(&self) -> Option<(&str, Option<&str>)> {
        match self {
            Self::Running(running) => Some((&running.model, running.serial.as_deref())),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct Response {
    ok: bool,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    device: Option<DeviceResponse>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    mismatch: Option<MismatchResponse>,
    #[serde(default)]
    sync_error: Option<String>,
    #[serde(default)]
    remote: Option<RemoteResponse>,
    #[serde(default)]
    simulated: bool,
}

#[derive(Deserialize)]
struct MismatchResponse {
    #[serde(default)]
    model: String,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    groups: Vec<MismatchGroupResponse>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    applying: bool,
}

#[derive(Deserialize)]
struct MismatchGroupResponse {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    items: Vec<String>,
}

#[derive(Deserialize)]
struct DeviceResponse {
    model: String,
    #[serde(default)]
    serial: Option<String>,
}

#[derive(Deserialize)]
struct RemoteResponse {
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    clients: Vec<String>,
}

impl RemoteResponse {
    fn into_info(self) -> RemoteInfo {
        RemoteInfo {
            endpoint: self.endpoint.unwrap_or_else(remote_endpoint),
            clients: self.clients,
        }
    }
}

fn remote_info(remote: Option<RemoteResponse>) -> RemoteInfo {
    remote.map(RemoteResponse::into_info).unwrap_or_else(|| RemoteInfo {
        endpoint: remote_endpoint(),
        clients: Vec::new(),
    })
}

fn socket_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(base.join("totalcontrol").join("settings.sock"))
}

/// The address TotalMix Remote connects to.
pub fn remote_endpoint() -> String {
    totalcontrol_core::tray_config::endpoint()
}

/// Ask the daemon what it serves.  A refused socket is `Stopped`; an answer
/// with no device is `NoDevice`, which is a running server.
pub fn probe() -> Probe {
    let Some(path) = socket_path() else {
        return Probe::Stopped;
    };
    let Ok(mut stream) = UnixStream::connect(path) else {
        return Probe::Stopped;
    };
    if stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .is_err()
    {
        return Probe::Stopped;
    }
    if stream.write_all(b"{\"op\":\"get\"}\n").is_err() {
        return Probe::Stopped;
    }
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return Probe::Stopped;
    }
    parse_probe(&line)
}

impl MismatchResponse {
    fn into_info(self) -> Mismatch {
        Mismatch {
            model: self.model,
            serial: self.serial,
            unit: self.unit,
            groups: self
                .groups
                .into_iter()
                .map(|group| MismatchGroup {
                    id: group.id,
                    label: group.label,
                    items: group.items,
                })
                .collect(),
            error: self.error,
            applying: self.applying,
        }
    }
}

fn parse_probe(line: &str) -> Probe {
    let Ok(response) = serde_json::from_str::<Response>(line) else {
        return Probe::Stopped;
    };
    let pid = response.pid.unwrap_or(0);
    let remote = remote_info(response.remote);
    if let Some(pending) = response.mismatch {
        return Probe::Mismatch {
            pid,
            pending: pending.into_info(),
            remote,
        };
    }
    if !response.ok {
        return Probe::NoDevice {
            pid,
            error: response
                .error
                .unwrap_or_else(|| "this server has no device".into()),
            remote,
        };
    }
    match response.device {
        Some(device) => Probe::Running(Running {
            model: device.model,
            serial: device.serial,
            pid,
            remote,
            sync_error: response.sync_error,
            simulated: response.simulated,
        }),
        None => Probe::NoDevice {
            pid,
            error: "the server returned no device".into(),
            remote,
        },
    }
}

/// Switch the served unit inside the running daemon.  The listener sockets
/// and the Remote client's session stay; only the device behind them
/// changes.
pub fn switch(model: &str, serial: Option<&str>) -> Result<Running, String> {
    let path = socket_path().ok_or_else(|| "no runtime directory".to_string())?;
    let mut stream = UnixStream::connect(path)
        .map_err(|_| "TotalControl is not running".to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .map_err(|error| error.to_string())?;
    let line = serde_json::json!({
        "op": "switch",
        "model": model,
        "serial": serial,
    })
    .to_string();
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    BufReader::new(&stream)
        .read_line(&mut response)
        .map_err(|error| error.to_string())?;
    let response: Response =
        serde_json::from_str(&response).map_err(|error| error.to_string())?;
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "the server refused the switch".into()));
    }
    let device = response
        .device
        .ok_or_else(|| "the server returned no device".to_string())?;
    Ok(Running {
        model: device.model,
        serial: device.serial,
        pid: response.pid.unwrap_or(0),
        remote: remote_info(response.remote),
        sync_error: response.sync_error,
        simulated: response.simulated,
    })
}


/// The daemon binary: this build directory first, then `PATH`.
pub fn binary() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALCONTROL_SERVER") {
        return PathBuf::from(path);
    }
    if let Some(exe) = std::env::current_exe().ok() {
        if let Some(dir) = exe.parent() {
            // The server binary is `totalcontrol`; the pre-rename
            // `totalcontrol-server` sibling still works during the
            // transition window.
            for name in ["totalcontrol", "totalcontrol-server"] {
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return sibling;
                }
            }
        }
    }
    PathBuf::from("totalcontrol")
}

/// The server invocation: one TCS for every present unit.  Its supervisor
/// adopts the last served unit, then the tray selection, then the only
/// present unit, and waits while none is present.
pub fn server_args(address: &str) -> Vec<String> {
    vec![
        "--core".into(),
        "fireface".into(),
        "--model".into(),
        "auto".into(),
        "--http".into(),
        address.into(),
        "--udp".into(),
        address.into(),
    ]
}

fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))?;
    let dir = base.join("totalcontrol");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("server.log"))
}

/// Serialize starts so the watcher and a click cannot spawn two servers.
fn start_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// Start one server if none answers, then confirm it answers.
///
/// This is the single transition every path uses: the first launch, the
/// watcher and a unit selection.  TCS always runs; with no unit it waits.
pub fn ensure_server() -> Result<(), String> {
    if quitting() {
        return Ok(());
    }
    let _guard = start_lock().lock().unwrap_or_else(|error| error.into_inner());
    // A quit may have begun while this thread waited for the lock.
    if quitting() {
        return Ok(());
    }
    if !matches!(probe(), Probe::Stopped) {
        return Ok(());
    }
    start_server()
}

/// Start TCS and wait until its settings socket answers.
///
/// TCS is a service, not a child of the tray: it gets its own transient user
/// unit.  Where no user manager answers, it is spawned directly and the
/// postcondition check still decides success.
fn start_server() -> Result<(), String> {
    let args = server_args(&totalcontrol_core::tray_config::endpoint());
    let mut spawned_by_systemd = false;
    if let Some(log) = log_path() {
        let _ = Command::new("systemctl")
            .args(["--user", "reset-failed", "totalcontrol.service"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let log_property = format!("StandardOutput=append:{}", log.display());
        let err_property = format!("StandardError=append:{}", log.display());
        let started = Command::new("systemd-run")
            .args([
                "--user",
                "--unit=totalcontrol",
                "--collect",
                "--quiet",
                "-p",
                &log_property,
                "-p",
                &err_property,
            ])
            .arg(binary())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        spawned_by_systemd = started.map(|status| status.success()).unwrap_or(false);
    }

    let mut child = if spawned_by_systemd {
        None
    } else {
        let mut command = Command::new(binary());
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        match log_path() {
            Some(path) => match std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                Ok(file) => {
                    command.stderr(Stdio::from(file));
                }
                Err(_) => {
                    command.stderr(Stdio::null());
                }
            },
            None => {
                command.stderr(Stdio::null());
            }
        }
        Some(
            command
                .spawn()
                .map_err(|error| format!("cannot start TotalControl: {error}"))?,
        )
    };

    // Postcondition: the settings socket answers.  With no unit that is a
    // valid `waiting` answer, not a failure.  A child that exits first means
    // the start failed; its reason is in the server log.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(20);
    while Instant::now() < deadline {
        if spawned_by_systemd
            && started.elapsed() > Duration::from_secs(2)
            && systemd_unit_failed()
        {
            return Err("TotalControl failed to start; see the server log".into());
        }
        if let Some(child) = child.as_mut() {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| format!("cannot watch TotalControl: {error}"))?
            {
                return Err(format!(
                    "TotalControl exited ({status}); see the server log"
                ));
            }
        }
        if !matches!(probe(), Probe::Stopped) {
            // Hand a directly spawned child to a reaper thread so it is
            // waited for when it exits instead of lingering as a zombie.
            if let Some(mut child) = child.take() {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("TotalControl did not answer in time".into())
}

/// Reach the same verified state from every path.  A running server switches
/// its device under the live listeners; a stopped one is started first.  The
/// Remote client's session and ports survive a switch.
pub fn switch_to(model: &str, serial: &str) -> Result<Running, String> {
    let unit = scan()
        .into_iter()
        .find(|unit| unit.matches(model, Some(serial)))
        .ok_or_else(|| format!("{model} is no longer present"))?;
    if !unit.compatible {
        return Err("the driver does not serve this build".into());
    }
    ensure_server()?;
    match probe() {
        Probe::Running(running)
            if unit.matches(
                &running.model,
                running.serial.as_deref().filter(|serial| !serial.is_empty()),
            ) =>
        {
            Ok(running)
        }
        _ => {
            let switched = switch(unit.switch_arg, Some(&unit.serial))?;
            let same_serial = unit.serial.is_empty()
                || switched.serial.as_deref() == Some(unit.serial.as_str());
            if switched.model != unit.name() || !same_serial {
                return Err(format!(
                    "TotalControl switched to {} instead of {}",
                    switched.model,
                    unit.name()
                ));
            }
            Ok(switched)
        }
    }
}

/// Whether the transient server unit has already failed or gone away.
fn systemd_unit_failed() -> bool {
    let Ok(output) = Command::new("systemctl")
        .args([
            "--user",
            "show",
            "totalcontrol.service",
            "-p",
            "ActiveState",
            "--value",
        ])
        .output()
    else {
        return false;
    };
    matches!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "failed" | "inactive"
    )
}

/// Stop the server and wait until its settings socket no longer answers.
pub fn stop(pid: u32) -> Result<(), String> {
    if pid == 0 {
        return Err("the running server did not report its process id".into());
    }
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .map_err(|error| format!("cannot signal TotalControl: {error}"))?;
    if !status.success() {
        return Err(format!("cannot signal process {pid}: {status}"));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if matches!(probe(), Probe::Stopped) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("TotalControl did not stop in time".into())
}

/// Stop TCS cleanly on Quit.  The quitting flag keeps the watcher from
/// starting it again.  The start lock waits out an in-flight start, so the
/// stop always reaches the process the tray just spawned.
pub fn shutdown() -> Result<(), String> {
    QUITTING.store(true, Ordering::SeqCst);
    let _guard = start_lock().lock().unwrap_or_else(|error| error.into_inner());
    match probe() {
        Probe::Stopped => Ok(()),
        Probe::Running(running) => stop(running.pid),
        Probe::NoDevice { pid, .. } | Probe::Mismatch { pid, .. } => stop(pid),
    }
}

/// The unit the user chose last, kept in `tray.json`.
pub fn load_selection() -> Selection {
    totalcontrol_core::tray_config::load()
}

pub fn save_selection(model: &str, serial: &str) -> Result<(), String> {
    totalcontrol_core::tray_config::save_selection(model, serial)
}

#[cfg(test)]
mod tests {
    use super::{
        model_arg, parse_probe, server_args, Probe, RunState, Selection, Unit,
    };
    use totalcontrol_core::fireface::device::Model;

    fn unit(model: Model) -> Unit {
        Unit {
            name: model.name().to_string(),
            switch_arg: model_arg(model),
            serial: "test".into(),
            compatible: true,
        }
    }

    /// One server for every present unit: `--model auto` lets its supervisor
    /// adopt the last served unit or wait, so the tray passes no unit here.
    #[test]
    fn the_server_is_started_once_for_auto_selection() {
        assert_eq!(
            server_args("127.0.0.2:7010"),
            vec![
                "--core", "fireface", "--model", "auto", "--http",
                "127.0.0.2:7010", "--udp", "127.0.0.2:7010",
            ]
        );
        assert_eq!(model_arg(Model::Uc), "uc");
    }

    #[test]
    fn a_unit_label_names_the_card_and_an_incompatible_driver() {
        let mut info = unit(Model::Uc);
        assert_eq!(info.label(), "Fireface UC (test)");
        info.compatible = false;
        assert_eq!(info.label(), "Fireface UC (test) — driver ABI mismatch");
    }

    #[test]
    fn a_unit_matches_by_model_and_serial() {
        let info = unit(Model::Ucx);
        assert!(info.matches("Fireface UCX", Some("test")));
        assert!(!info.matches("Fireface UCX", Some("other")));
        assert!(!info.matches("Fireface UC", None));
    }

    #[test]
    fn the_selection_file_is_plain_model_and_serial() {
        let selection: Selection =
            serde_json::from_str(r#"{"model":"Fireface UCX","serial":"x"}"#).expect("parse");
        assert_eq!(selection.model.as_deref(), Some("Fireface UCX"));
        assert_eq!(selection.serial.as_deref(), Some("x"));
        let empty: Selection = serde_json::from_str("{}").expect("parse empty");
        assert_eq!(empty.model, None);
    }

    #[test]
    fn a_running_answer_names_the_unit_and_the_remote_listener() {
        let probe = parse_probe(
            r#"{"ok":true,"pid":7,"device":{"model":"Fireface UCX","serial":"x"},"remote":{"endpoint":"127.0.0.2:7010","clients":["127.0.0.1"]}}"#,
        );
        let Probe::Running(running) = probe else {
            panic!("a successful answer is a running server");
        };
        assert_eq!(running.model, "Fireface UCX");
        assert_eq!(running.pid, 7);
        assert_eq!(running.remote.endpoint, "127.0.0.2:7010");
        assert_eq!(running.remote.clients, vec!["127.0.0.1".to_string()]);
        let state = RunState::from_probe(Probe::Running(running));
        assert_eq!(state.title(), "Connected");
        assert_eq!(state.identity().as_deref(), Some("Fireface UCX (x)"));
        assert_eq!(state.status_line(), "Connected — Fireface UCX (x)");
    }

    /// A mock never owns the hardware settings socket, but its answer still
    /// carries the marker so a client that reaches it can tell.
    #[test]
    fn a_simulated_answer_is_marked() {
        let probe = parse_probe(
            r#"{"ok":true,"pid":7,"simulated":true,"device":{"model":"Fireface UCX","serial":"x"}}"#,
        );
        let Probe::Running(running) = probe else {
            panic!("a simulated answer is still a running server");
        };
        assert!(running.simulated);
    }

    #[test]
    fn an_answer_without_a_device_is_a_running_daemon_with_no_unit() {
        let probe = parse_probe(
            r#"{"ok":false,"pid":7,"error":"this server has no device","remote":{"endpoint":"127.0.0.2:7010","clients":[]}}"#,
        );
        assert!(matches!(probe, Probe::NoDevice { pid: 7, .. }));
        let state = RunState::from_probe(probe);
        assert!(!state.busy());
        assert_eq!(state.title(), "Disconnected");
        assert_eq!(state.detail(), "No device detected");
        assert!(state.identity().is_none());
        assert_eq!(state.remote().endpoint, "127.0.0.2:7010");
    }

    #[test]
    fn a_pending_mismatch_is_a_running_daemon_with_a_question() {
        let probe = parse_probe(
            r#"{"ok":false,"pid":7,"error":"a startup mismatch is pending","mismatch":{"model":"Fireface UCX","serial":"x","unit":"key","groups":[{"id":"channel_fx","label":"Channel and FX settings","items":["AN3 Level"]}],"applying":false},"remote":{"endpoint":"127.0.0.2:7010","clients":[]}}"#,
        );
        let Probe::Mismatch {
            pid,
            pending,
            remote,
        } = probe
        else {
            panic!("a pending mismatch is a question");
        };
        assert_eq!(pid, 7);
        assert_eq!(pending.model, "Fireface UCX");
        assert_eq!(pending.items(), vec!["AN3 Level"]);
        assert!(!pending.applying);
        assert_eq!(remote.endpoint, "127.0.0.2:7010");
        let state = RunState::from_probe(Probe::Mismatch {
            pid,
            pending,
            remote,
        });
        assert!(!state.busy());
        assert_eq!(state.title(), "Startup mismatch");
        assert!(state.served().is_none());
        assert!(state.mismatch().is_some());
    }

    #[test]
    fn a_refused_or_malformed_answer_is_stopped() {
        assert_eq!(parse_probe(""), Probe::Stopped);
        assert_eq!(parse_probe("not json"), Probe::Stopped);
    }
}
