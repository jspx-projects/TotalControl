//! Device discovery and daemon control for the TotalDaemon tray.
//!
//! The policy is one Fireface at a time.  Selecting a unit stops the running
//! daemon, starts it again on the chosen unit and waits until the unit
//! answers through the settings socket.  The selection is stored per user, so
//! the next start offers the same unit.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

use totalcontrol_core::fireface::device::{DeviceInfo, Model};

/// The tray configuration: the last served unit and the Remote port.
pub use totalcontrol_core::tray_config::Config as Selection;

/// One discovered unit, as the menu needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub model: Model,
    pub card: i32,
    pub serial: String,
    /// The driver ABI serves this build.
    pub compatible: bool,
}

impl Unit {
    pub fn name(&self) -> &'static str {
        self.model.name()
    }

    /// `Fireface UCX (card 0)`, with the driver warning when unusable.
    pub fn label(&self) -> String {
        let base = format!("{} (card {})", self.name(), self.card);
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

/// Every hwdep-visible Fireface, compatible or not.
pub fn scan() -> Vec<Unit> {
    totalcontrol_core::fireface::device::Fireface::enumerate_all()
        .into_iter()
        .map(|info: DeviceInfo| {
            let compatible = info.abi_compatible();
            Unit {
                model: info.model,
                card: info.card,
                serial: info.serial,
                compatible,
            }
        })
        .collect()
}

/// The daemon's argument for a model.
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
    /// A post-write difference the daemon still reports.
    pub sync_error: Option<String>,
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
    Stopping,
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

    /// A start, switch or stop is in progress.
    pub fn busy(&self) -> bool {
        matches!(self, Self::Starting(_) | Self::Stopping)
    }

    /// The headline: what the daemon serves, not how it got there.
    pub fn title(&self) -> String {
        match self {
            Self::Running(running) => format!("Connected {}", running.model),
            Self::Mismatch { .. } => "Startup mismatch".into(),
            _ => "Disconnected".into(),
        }
    }

    /// The reason under the headline.
    pub fn detail(&self) -> String {
        match self {
            Self::Stopped => "TotalDaemon stopped".into(),
            Self::Starting(model) => format!("Starting {model}…"),
            Self::Stopping => "Stopping TotalDaemon…".into(),
            // The Remote section carries the endpoint; a running daemon needs
            // no second line under the headline.
            Self::Running(running) => running.sync_error.clone().unwrap_or_default(),
            Self::Mismatch { pending, .. } => pending
                .error
                .clone()
                .unwrap_or_else(|| format!("Choose how to reconcile {}", pending.model)),
            Self::NoDevice { error, .. } => {
                if error.contains("no device") {
                    "No Fireface connected".into()
                } else {
                    error.clone()
                }
            }
            Self::Failed(error) => error.clone(),
        }
    }

    /// The headline and, when there is one, the reason on one line.
    pub fn status_line(&self) -> String {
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

    /// The daemon process, when one answers.
    pub fn pid(&self) -> Option<u32> {
        match self {
            Self::Running(running) => Some(running.pid),
            Self::Mismatch { pid, .. } => Some(*pid),
            Self::NoDevice { pid, .. } => Some(*pid),
            _ => None,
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
/// with no device is `NoDevice`, which is a running daemon.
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
                .unwrap_or_else(|| "this daemon has no device".into()),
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
        }),
        None => Probe::NoDevice {
            pid,
            error: "the daemon returned no device".into(),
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
        .map_err(|_| "TotalDaemon is not running".to_string())?;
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
            .unwrap_or_else(|| "the daemon refused the switch".into()));
    }
    let device = response
        .device
        .ok_or_else(|| "the daemon returned no device".to_string())?;
    Ok(Running {
        model: device.model,
        serial: device.serial,
        pid: response.pid.unwrap_or(0),
        remote: remote_info(response.remote),
        sync_error: response.sync_error,
    })
}

/// Answer the pending startup question.  The daemon applies the choice in
/// the blocked open transition; this call returns once the choice is
/// accepted.
pub fn answer(choice: &str) -> Result<(), String> {
    let path = socket_path().ok_or_else(|| "no runtime directory".to_string())?;
    let mut stream = UnixStream::connect(path)
        .map_err(|_| "TotalDaemon is not running".to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| error.to_string())?;
    let line = serde_json::json!({
        "op": "mismatch",
        "choice": choice,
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
            .unwrap_or_else(|| "the daemon refused the answer".into()));
    }
    Ok(())
}

/// The daemon binary: this build directory first, then `PATH`.
pub fn binary() -> PathBuf {
    if let Some(path) = std::env::var_os("TOTALCONTROL_SERVER") {
        return PathBuf::from(path);
    }
    if let Some(sibling) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("totalcontrol-server")))
    {
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("totalcontrol-server")
}

/// The server invocation for one unit.
pub fn start_args(unit: &Unit, id: u32) -> Vec<String> {
    start_args_at(unit, id, &totalcontrol_core::tray_config::endpoint())
}

fn start_args_at(unit: &Unit, id: u32, address: &str) -> Vec<String> {
    let mut args = vec![
        "--core".into(),
        "fireface".into(),
        "--model".into(),
        model_arg(unit.model).into(),
        "--id".into(),
        id.to_string(),
        "--http".into(),
        address.into(),
        "--udp".into(),
        address.into(),
    ];
    if !unit.serial.is_empty() {
        args.push("--serial".into());
        args.push(unit.serial.clone());
    }
    args
}

fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))?;
    let dir = base.join("totalcontrol");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("daemon.log"))
}

fn id_now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}

/// Start the daemon on `unit` and wait until it answers for that unit.
///
/// The daemon is a service, not a child of the tray: it gets its own
/// transient user unit, so quitting or restarting the tray leaves it
/// serving.  Where no user manager answers, it is spawned directly and the
/// postcondition check still decides success.
pub fn start(unit: &Unit) -> Result<Running, String> {
    let args = start_args(unit, id_now());
    let mut spawned_by_systemd = false;
    if let Some(log) = log_path() {
        let _ = Command::new("systemctl")
            .args(["--user", "reset-failed", "totaldaemon.service"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let log_property = format!("StandardOutput=append:{}", log.display());
        let err_property = format!("StandardError=append:{}", log.display());
        let started = Command::new("systemd-run")
            .args([
                "--user",
                "--unit=totaldaemon",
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
                .map_err(|error| format!("cannot start the daemon: {error}"))?,
        )
    };

    // Postcondition: the daemon answers for the chosen unit.  A child that
    // exits first means the start failed; its reason is in the daemon log.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(20);
    let mut last_error = None;
    while Instant::now() < deadline {
        if spawned_by_systemd
            && started.elapsed() > Duration::from_secs(2)
            && systemd_unit_failed()
        {
            return Err("the daemon failed to start; see the daemon log".into());
        }
        if let Some(child) = child.as_mut() {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| format!("cannot watch the daemon: {error}"))?
            {
                return Err(format!("the daemon exited ({status}); see the daemon log"));
            }
        }
        match probe() {
            Probe::Running(running) => {
                let same_serial = unit.serial.is_empty()
                    || running.serial.as_deref() == Some(unit.serial.as_str());
                if running.model == unit.name() && same_serial {
                    return Ok(running);
                }
            }
            Probe::NoDevice { error, .. } => {
                // The daemon is alive but serves no unit.  Report its reason
                // instead of waiting the full timeout; the daemon keeps
                // waiting and adopts a unit when one appears.
                if started.elapsed() >= Duration::from_secs(2) {
                    return Err(error);
                }
                last_error = Some(error);
            }
            // The unit is held for the startup question.  Keep waiting; the
            // answer is sent through the popup and the daemon then serves.
            Probe::Mismatch { .. } => {}
            Probe::Stopped => {}
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(last_error.unwrap_or_else(|| "the daemon did not answer in time".into()))
}

/// Reach the same verified state from every path: a running daemon switches
/// its device under the live listeners, and a stopped one starts on the
/// chosen unit.  The Remote client's session and ports survive a switch.
pub fn switch_to(model: &str, serial: &str) -> Result<Running, String> {
    let unit = scan()
        .into_iter()
        .find(|unit| unit.matches(model, Some(serial)))
        .ok_or_else(|| format!("{model} is no longer connected"))?;
    if !unit.compatible {
        return Err("the driver ABI does not serve this build".into());
    }
    match probe() {
        Probe::Stopped => start(&unit),
        Probe::Running(running)
            if unit.matches(
                &running.model,
                running.serial.as_deref().filter(|serial| !serial.is_empty()),
            ) =>
        {
            Ok(running)
        }
        Probe::Running(_) | Probe::NoDevice { .. } | Probe::Mismatch { .. } => {
            let switched = switch(model_arg(unit.model), Some(&unit.serial))?;
            let same_serial = unit.serial.is_empty()
                || switched.serial.as_deref() == Some(unit.serial.as_str());
            if switched.model != unit.name() || !same_serial {
                return Err(format!(
                    "the daemon switched to {} instead of {}",
                    switched.model,
                    unit.name()
                ));
            }
            Ok(switched)
        }
    }
}

/// Whether the transient daemon unit has already failed or gone away.
fn systemd_unit_failed() -> bool {
    let Ok(output) = Command::new("systemctl")
        .args([
            "--user",
            "show",
            "totaldaemon.service",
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

/// Stop the daemon and wait until its settings socket no longer answers.
pub fn stop(pid: u32) -> Result<(), String> {
    if pid == 0 {
        return Err("the running daemon did not report its process id".into());
    }
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .map_err(|error| format!("cannot signal the daemon: {error}"))?;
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
    Err("the daemon did not stop in time".into())
}

/// The unit the user chose last, kept in `totaldaemon.json`.
pub fn load_selection() -> Selection {
    totalcontrol_core::tray_config::load()
}

pub fn save_selection(model: &str, serial: &str) -> Result<(), String> {
    totalcontrol_core::tray_config::save_selection(model, serial)
}

#[cfg(test)]
mod tests {
    use super::{
        model_arg, parse_probe, start_args_at, Probe, RunState, Selection, Unit,
    };
    use totalcontrol_core::fireface::device::Model;

    fn unit(model: Model) -> Unit {
        Unit {
            model,
            card: 0,
            serial: "test".into(),
            compatible: true,
        }
    }

    #[test]
    fn the_server_gets_the_unit_model_and_the_remote_address() {
        let args = start_args_at(&unit(Model::Ucx), 42, "127.0.0.2:7010");
        assert_eq!(
            args,
            vec![
                "--core", "fireface", "--model", "ucx", "--id", "42", "--http",
                "127.0.0.2:7010", "--udp", "127.0.0.2:7010", "--serial", "test",
            ]
        );
        assert_eq!(model_arg(Model::Uc), "uc");
    }

    #[test]
    fn a_unit_label_names_the_card_and_an_incompatible_driver() {
        let mut info = unit(Model::Uc);
        assert_eq!(info.label(), "Fireface UC (card 0)");
        info.compatible = false;
        assert_eq!(info.label(), "Fireface UC (card 0) — driver ABI mismatch");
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
            panic!("a successful answer is a running daemon");
        };
        assert_eq!(running.model, "Fireface UCX");
        assert_eq!(running.pid, 7);
        assert_eq!(running.remote.endpoint, "127.0.0.2:7010");
        assert_eq!(running.remote.clients, vec!["127.0.0.1".to_string()]);
        assert_eq!(
            RunState::from_probe(Probe::Running(running)).title(),
            "Connected Fireface UCX"
        );
    }

    #[test]
    fn an_answer_without_a_device_is_a_running_daemon_with_no_unit() {
        let probe = parse_probe(
            r#"{"ok":false,"pid":7,"error":"this daemon has no device","remote":{"endpoint":"127.0.0.2:7010","clients":[]}}"#,
        );
        assert!(matches!(probe, Probe::NoDevice { pid: 7, .. }));
        let state = RunState::from_probe(probe);
        assert!(!state.busy());
        assert_eq!(state.title(), "Disconnected");
        assert_eq!(state.detail(), "No Fireface connected");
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
