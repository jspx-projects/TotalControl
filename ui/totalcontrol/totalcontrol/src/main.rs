//! `totalcontrol-server` — one device model, served to every front-end.
//!
//! The server owns the model and the meters.  The Remote client is a binding:
//! it reads the state over HTTP and writes parameters over UDP.  The device
//! layer behind the model is a trait, so the same server runs against a
//! captured blob today and a real unit later.
//!
//! ```text
//! cargo run -p totalcontrol-server -- --state state.bin --device "Fireface UCX (1)"
//! ```

use std::env;
use std::net::{IpAddr, SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};
use serde_json::Value;
use totalcontrol_core::audio_path;
use totalcontrol_core::pw_clock;
use totalcontrol_core::RmeDevice as _;

use totalcontrol::backend::{Backend, BlobBackend};
use totalcontrol::core_backend::Device as CoreDevice;
use totalcontrol::http::{self, Device};
use totalcontrol::live_state;
use totalcontrol::mismatch::{
    log_items, Answer, Group as MismatchGroup, Item as MismatchItem, Pending as PendingMismatch,
    SettingsComparison, DumpComparison, Slot as MismatchSlot,
};
use totalcontrol::record::{parse_key, Key};
use totalcontrol::remote_client::{Client, ProbeStep};
use totalcontrol::remote_session::{self, RemoteSessions};
use totalcontrol::settings::{
    adopt_running_rate, apply_quantum_transfer, served_card_and_run_seq, served_card_id,
};
use totalcontrol::tcs_settings::{Settings as TcsSettings, StartupSync};
use totalcontrol::udp;

const USAGE: &str = "\
totalcontrol-server — serve one device model to TotalMix Remote

    --core <device>   serve a totalcontrol-core device (mock, fireface, packed)
    --model <name>    model for --core mock and --core fireface: ucx, uc
                      (fireface also accepts auto, packed)
    --serial <id>     select one physical unit by serial with --model
    --state <path>    seed TCS-state from a captured blob; with --core,
                      TCS-state is saved per unit under <data>/state
    --device <name>   device name in the list (default: the opened unit)
    --id <number>     device id; change it to make a client reload (default: 1)
    --http <addr>     HTTP address (default: 0.0.0.0:7009)
    --udp <addr>      UDP address (default: 0.0.0.0:7009)
    --meters <path>   replay a captured 264-byte meter frame
    --reply-port <n>  send UDP replies to this port instead of the UDP port
    --extra <path>    add records from a profile blob that the serializer omits

Client mode (drive a running TotalMix FX):

    --connect <host>  connect to this TotalMix FX host instead of serving
    --connect-port <n>  Remote TCP/UDP port (default: 7009)
    --host-port <n>   local UDP reply port; must equal the Remote port (default: 7009)
    --local-address <ip>  bind the client host port on this local address
    --get <key>       print one record value (8 hex digits)
    --set <key> <v>   write one record and wait for the state
    --wait-ms <n>     set confirmation timeout (default: 5000)
    --dump-state <path>  write the fetched state blob
    --probe <path>    client mode: apply each key value [label] line
    --probe-pause-ms <n>  pause between probe steps (default: 300)
    --probe-hold-ms <n>  pause after a probe write, before its restore
    --no-session-wait  development: do not wait for the first state delta
    --no-gui           do not launch the same-host GUI child
    --no-tray          serve without the TotalControl tray (headless)
    --reset-bal-pan    serve with the ResetBalPan host preference on
    --no-link-rev      serve with the LinkRev host preference off
    --link-rev-main    serve with the LinkRevMain host preference on
    --dump-after <path>  write the state after the probe
";

struct Config {
    core: Option<String>,
    model: Option<String>,
    serial: Option<String>,
    state: Option<PathBuf>,
    device: Option<String>,
    id: u32,
    http: String,
    udp: String,
    /// Whether `--http` was given; an explicit address beats the stored
    /// Remote port.
    http_explicit: bool,
    /// Whether `--udp` was given; an explicit address beats the stored
    /// Remote port.
    udp_explicit: bool,
    meters: Option<PathBuf>,
    reply_port: Option<u16>,
    extra: Option<PathBuf>,
    connect: Option<String>,
    connect_port: u16,
    host_port: u16,
    local_address: Option<IpAddr>,
    get: Option<Key>,
    set: Option<(Key, f32)>,
    wait_ms: u64,
    dump_state: Option<PathBuf>,
    probe: Option<PathBuf>,
    probe_pause_ms: u64,
    probe_hold_ms: u64,
    no_session_wait: bool,
    no_gui: bool,
    no_tray: bool,
    dump_after: Option<PathBuf>,
    reset_balance_pan: bool,
    link_rev: bool,
    link_rev_main: bool,
}

impl Config {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut config = Self {
            core: None,
            model: None,
            serial: None,
            state: None,
            device: None,
            id: 1,
            http: "0.0.0.0:7009".to_string(),
            udp: "0.0.0.0:7009".to_string(),
            http_explicit: false,
            udp_explicit: false,
            meters: None,
            reply_port: None,
            extra: None,
            connect: None,
            connect_port: 7009,
            host_port: 7009,
            local_address: None,
            get: None,
            set: None,
            wait_ms: 5000,
            dump_state: None,
            probe: None,
            probe_pause_ms: 300,
            probe_hold_ms: 0,
            no_session_wait: false,
            no_gui: false,
            no_tray: false,
            dump_after: None,
            reset_balance_pan: false,
            link_rev: true,
            link_rev_main: false,
        };
        let mut args = args.peekable();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--core" => config.core = Some(value()?),
                "--model" => config.model = Some(value()?),
                "--serial" => config.serial = Some(value()?),
                "--state" => config.state = Some(PathBuf::from(value()?)),
                "--device" => config.device = Some(value()?),
                "--id" => config.id = value()?.parse().map_err(|_| "bad --id")?,
                "--http" => {
                    config.http = value()?;
                    config.http_explicit = true;
                }
                "--udp" => {
                    config.udp = value()?;
                    config.udp_explicit = true;
                }
                "--meters" => config.meters = Some(PathBuf::from(value()?)),
                "--reply-port" => {
                    config.reply_port = Some(value()?.parse().map_err(|_| "bad --reply-port")?)
                }
                "--extra" => config.extra = Some(PathBuf::from(value()?)),
                "--connect" => config.connect = Some(value()?),
                "--connect-port" => {
                    config.connect_port = value()?.parse().map_err(|_| "bad --connect-port")?
                }
                "--host-port" => {
                    config.host_port = value()?.parse().map_err(|_| "bad --host-port")?
                }
                "--local-address" => {
                    config.local_address =
                        Some(value()?.parse().map_err(|_| "bad --local-address")?)
                }
                "--get" => config.get = Some(parse_key(&value()?)?),
                "--set" => {
                    let key = parse_key(&value()?)?;
                    let number: f32 = value()?.parse().map_err(|_| "bad set value")?;
                    config.set = Some((key, number));
                }
                "--wait-ms" => config.wait_ms = value()?.parse().map_err(|_| "bad --wait-ms")?,
                "--dump-state" => config.dump_state = Some(PathBuf::from(value()?)),
                "--probe" => config.probe = Some(PathBuf::from(value()?)),
                "--probe-pause-ms" => {
                    config.probe_pause_ms = value()?.parse().map_err(|_| "bad --probe-pause-ms")?
                }
                "--probe-hold-ms" => {
                    config.probe_hold_ms = value()?.parse().map_err(|_| "bad --probe-hold-ms")?
                }
                "--no-session-wait" => config.no_session_wait = true,
                "--no-gui" => config.no_gui = true,
                "--no-tray" => config.no_tray = true,
                "--reset-bal-pan" => config.reset_balance_pan = true,
                "--link-rev" => config.link_rev = true,
                "--no-link-rev" => config.link_rev = false,
                "--link-rev-main" => config.link_rev_main = true,
                "--dump-after" => config.dump_after = Some(PathBuf::from(value()?)),
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(config)
    }
}

fn run_client(config: &Config, host: &str) -> Result<(), String> {
    let wait = !config.no_session_wait;
    let mut client = match config.local_address {
        Some(address) => Client::connect_on_with_wait(
            host,
            config.connect_port,
            SocketAddr::new(address, config.host_port),
            config.device.as_deref(),
            wait,
        ),
        None => Client::connect_with_wait(
            host,
            config.connect_port,
            config.host_port,
            config.device.as_deref(),
            wait,
        ),
    }
    .map_err(|error| format!("connect {host}: {error}"))?;
    println!(
        "device {} id {} nonce {:02x?} records {}",
        client.device,
        client.id,
        client.nonce(),
        client.state().len()
    );
    if let Some(path) = &config.dump_state {
        client
            .dump_state(path)
            .map_err(|error| format!("dump state: {error}"))?;
        println!("state written to {}", path.display());
    }
    if let Some(key) = config.get {
        match client.get(key).map_err(|error| error.to_string())? {
            Some(value) => println!("{key:02x?} = {value}"),
            None => println!("{key:02x?} is absent"),
        }
    }
    if let Some((key, value)) = config.set {
        let old = client.get(key).map_err(|error| error.to_string())?;
        client
            .set_f32(key, value)
            .map_err(|error| format!("set: {error}"))?;
        let confirmed = client
            .wait_for(key, value, Duration::from_millis(config.wait_ms))
            .map_err(|error| error.to_string())?;
        println!(
            "{key:02x?}: {} -> {value} ({})",
            old.map(|value| value.to_string())
                .unwrap_or_else(|| "absent".to_string()),
            if confirmed {
                "confirmed"
            } else {
                "not confirmed"
            }
        );
        if !confirmed {
            return Err("state did not reach the written value".to_string());
        }
    }
    if let Some(path) = &config.probe {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("read probe {}: {error}", path.display()))?;
        let mut steps = Vec::new();
        for (line_no, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split_whitespace();
            let key_text = fields
                .next()
                .ok_or_else(|| format!("probe line {}: key missing", line_no + 1))?;
            let value_text = fields
                .next()
                .ok_or_else(|| format!("probe line {}: value missing", line_no + 1))?;
            let key = parse_key(key_text)
                .map_err(|error| format!("probe line {}: {error}", line_no + 1))?;
            let value: f32 = value_text
                .parse()
                .map_err(|_| format!("probe line {}: bad value", line_no + 1))?;
            let label = fields.collect::<Vec<_>>().join(" ");
            steps.push(ProbeStep { key, value, label });
        }
        let results = client
            .probe(
                &steps,
                Duration::from_millis(config.probe_pause_ms),
                Duration::from_millis(config.probe_hold_ms),
            )
            .map_err(|error| format!("probe: {error}"))?;
        for result in &results {
            println!(
                "{:02x?} {} {:?} -> {:.3} ({}, restore {})",
                result.step.key,
                result.step.label,
                result.old,
                result.step.value,
                if result.confirmed { "confirmed" } else { "NO" },
                if result.restored { "ok" } else { "NO" }
            );
        }
        if let Some(path) = &config.dump_after {
            client
                .dump_state(path)
                .map_err(|error| format!("dump after: {error}"))?;
            println!("state after probe written to {}", path.display());
        }
    }
    Ok(())
}

/// Bind the UDP socket with `SO_REUSEADDR`.
///
/// A TotalMix Remote client on the same machine binds the wildcard host port.
/// The daemon binds a specific address on that same port; the two can share it
/// only when both sockets allow reuse.  UDP has no connection state, so the
/// option costs nothing.
fn bind_udp_reuse(address: &str) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let target: std::net::SocketAddr = address
        .parse()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad udp address"))?;
    let socket = Socket::new(
        Domain::for_address(target),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    socket.set_reuse_address(true)?;
    socket.bind(&target.into())?;
    Ok(socket.into())
}

/// The legacy live-state file for one served device.
///
/// This is a migration input.  New state is stored per unit by
/// [`totalcontrol_core::workspace::state_path`].
fn legacy_state_path(device_name: &str) -> PathBuf {
    let mut safe = String::new();
    for c in device_name.chars() {
        let ch = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if ch == '-' && safe.ends_with('-') {
            continue;
        }
        safe.push(ch);
    }
    let safe = safe.trim_matches('-');
    let name = if safe.is_empty() { "device" } else { safe };
    totalcontrol_core::workspace::data_dir()
        .join("remote")
        .join(format!("{name}.bin"))
}

/// Whether a file starts like a JSON TCS-state document.
fn looks_like_state_document(data: &[u8]) -> bool {
    data.iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        == Some(b'{')
}

/// Reset the open unit to the default mixer.
///
/// The first-run and invalid-state paths use the same Total Reset transition
/// as a captured default scene.
fn apply_default_state(backend: &mut dyn Backend) {
    let reset = [0x05, 0x00, 0x00, 0xd0];
    let _ = backend.apply(&[(reset, totalcontrol::record::f32_value(5002.0))]);
}

/// Where an opened unit's state document came from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StateSource {
    /// The explicit `--state` seed.
    Seed(PathBuf),
    /// The per-unit TCS-state file.
    Current,
    /// A legacy `remote/<name>.bin` file.
    Legacy(PathBuf),
    /// The default TCS-state, built with the Total Reset transition.
    Default,
}

impl StateSource {
    fn needs_write(&self) -> bool {
        !matches!(self, Self::Current)
    }

    fn label(&self) -> String {
        match self {
            Self::Seed(path) => format!("seed {}", path.display()),
            Self::Current => "the current TCS-state".to_string(),
            Self::Legacy(path) => format!("legacy state {}", path.display()),
            Self::Default => "the default TCS-state".to_string(),
        }
    }
}

/// Write TCS-state through a sibling temporary and a rename.
fn write_state_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGINT, on_signal as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as libc::sighandler_t);
    }
}

/// The same-host GUI binary: `$TOTALCONTROL_GUI`, then a sibling of this
/// executable (`TotalControl-GUI` first, the pre-rename name second), then
/// `PATH`. `None` when no candidate file exists.
fn gui_exe() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TOTALCONTROL_GUI") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["TotalControl-GUI", "totalcontrol-gui"] {
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
    }
    None
}

/// Whether the same-host GUI launch is opted out (`--no-gui` or
/// `TOTALCONTROL_NO_GUI`).
fn gui_disabled(config: &Config) -> bool {
    config.no_gui
        || std::env::var_os("TOTALCONTROL_NO_GUI").is_some_and(|v| v != "0")
}

/// A launched GUI child: its pid, the thread that reaps it, and whether
/// that thread has collected it.
struct GuiChild {
    pid: u32,
    reaper: std::thread::JoinHandle<()>,
    exited: Arc<AtomicBool>,
    /// Whether the child exited with a success status. A secondary
    /// launch against an already-running GUI exits successfully at
    /// once; the supervisor reads that as externally owned, not as a
    /// crash of its own child.
    exited_ok: Arc<AtomicBool>,
    spawned: Instant,
}

/// Launch the same-host GUI as a child of this server process.
///
/// The child carries `--served-by <server pid>`: the GUI exits when this
/// process is gone, however it dies. `PR_SET_PDEATHSIG` covers the window
/// before the GUI's own watchdog starts, and the reaper thread owns the
/// `Child` so the GUI is waited for on every path (no zombies).
fn spawn_gui_child(simulated: bool, minimized: bool) -> Result<GuiChild, String> {
    let exe = gui_exe().ok_or_else(|| "cannot find the GUI binary".to_string())?;
    let link = totalcontrol::link::socket_path(simulated)
        .ok_or_else(|| "no runtime directory for the GUI link".to_string())?;
    let mut command = std::process::Command::new(&exe);
    command
        .arg("--connect")
        .arg(link.as_os_str())
        .arg("--served-by")
        .arg(std::process::id().to_string());
    if minimized {
        command.arg("--minimized");
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        // The GUI's stderr is the server's log: its traces and panics
        // must survive, or a server-launched GUI fails silently.
        .stderr(std::process::Stdio::inherit());
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may already have died between fork and here.
            if libc::getppid() == 1 {
                return Err(std::io::Error::from_raw_os_error(libc::EPIPE));
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start the GUI: {error}"))?;
    let pid = child.id();
    let exited = Arc::new(AtomicBool::new(false));
    let exited_ok = Arc::new(AtomicBool::new(false));
    let exited_flag = Arc::clone(&exited);
    let ok_flag = Arc::clone(&exited_ok);
    let reaper = std::thread::spawn(move || {
        match child.wait() {
            Ok(status) => {
                info!("GUI child exited: {status}");
                ok_flag.store(status.success(), Ordering::SeqCst);
            }
            Err(error) => eprintln!("GUI child wait failed: {error}"),
        }
        exited_flag.store(true, Ordering::SeqCst);
    });
    info!("launched GUI child {pid}");
    Ok(GuiChild {
        pid,
        reaper,
        exited,
        exited_ok,
        spawned: Instant::now(),
    })
}

/// The tray's single-instance socket: `$XDG_RUNTIME_DIR/totalcontrol-server.sock`,
/// or the temp directory when no runtime dir is set (the same fallback the
/// tray uses to claim it).
fn tray_socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("totalcontrol-server.sock")
}

/// Whether the tray requirement is opted out (`--no-tray` or
/// `TOTALCONTROL_NO_TRAY`).
fn tray_disabled(config: &Config) -> bool {
    config.no_tray
        || std::env::var_os("TOTALCONTROL_NO_TRAY").is_some_and(|v| v != "0")
}

/// The tray is part of the product: a normally started server refuses to
/// run without it. The tray is started by the desktop/autostart entry and
/// starts this server itself; headless serving passes `--no-tray`.
fn require_tray_at(path: &Path) -> Result<(), String> {
    std::os::unix::net::UnixStream::connect(path).map_err(|error| {
        format!(
            "the TotalControl tray is not running ({}: {error}); \
             start TotalControl from the desktop entry or autostart, \
             or pass --no-tray for headless serving",
            path.display()
        )
    })?;
    Ok(())
}

fn require_tray() -> Result<(), String> {
    require_tray_at(&tray_socket_path())
}

/// No tray, no server: while the tray requirement applies, watch its
/// socket and start shutdown once it stops answering (three failed
/// one-second probes). This is the same flag the signal handler sets.
fn spawn_tray_watchdog(path: PathBuf) {
    std::thread::spawn(move || {
        let mut failures = 0u32;
        loop {
            if SHUTDOWN.load(Ordering::SeqCst) {
                return;
            }
            match std::os::unix::net::UnixStream::connect(&path) {
                Ok(_) => failures = 0,
                Err(_) => {
                    failures += 1;
                    if failures >= 3 {
                        eprintln!("the TotalControl tray is gone; shutting down");
                        SHUTDOWN.store(true, Ordering::SeqCst);
                        return;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

/// Stop the GUI child with SIGTERM and wait for the reaper to collect it.
fn stop_gui_child(gui: GuiChild) {
    unsafe {
        libc::kill(gui.pid as libc::pid_t, libc::SIGTERM);
    }
    let _ = gui.reaper.join();
}

/// Backoff between GUI launch attempts after a spawn failure or a
/// crashed child. A new adoption launches at once; the same adoption
/// waits out the backoff so a missing binary cannot spin the supervisor.
const GUI_RELAUNCH_BACKOFF: Duration = Duration::from_secs(5);

/// Whether an exited GUI child was a secondary launch against an
/// already-running GUI: a successful exit within two seconds of spawn.
/// Any other exit is the supervisor's own child ending.
fn gui_exit_is_secondary(exited_ok: bool, age: Duration) -> bool {
    exited_ok && age < Duration::from_secs(2)
}

/// Whether a launch attempt is due for `current`: never with nothing
/// served, at once for a new adoption, otherwise once the backoff since
/// the last failed or crashed attempt has elapsed.
fn gui_relaunch_due(attempt_for: &str, current: &str, next_attempt: Instant, now: Instant) -> bool {
    !current.is_empty() && (attempt_for != current || now >= next_attempt)
}

/// Own the same-host GUI's lifetime. The GUI process runs for as long
/// as this server runs on this host: the supervisor launches it on
/// every new device adoption and while a startup mismatch question
/// pends (never while waiting with no device), relaunches it with
/// backoff when its own child ends or a launch fails, and stops it on
/// server shutdown. The persisted show preference governs the window
/// only: off launches the child minimized, and a pending mismatch
/// always shows the window. A manually launched GUI is untouched:
/// a launch against one is a show or hide request to it via its
/// single-instance socket, the secondary exits successfully at once,
/// and that adoption then stays externally owned. Launch failures and
/// crashes are reported in `gui_error` for the tray popup.
fn spawn_gui_supervisor(
    served: Arc<RwLock<Device>>,
    mismatch: Arc<MismatchSlot>,
    simulated: bool,
    gui_error: Arc<Mutex<Option<String>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut gui: Option<GuiChild> = None;
        let mut attempt_for = String::new();
        let mut externally_owned_for = String::new();
        let mut shown_for: Option<String> = None;
        let mut next_attempt = Instant::now();
        let report = |gui_error: &Arc<Mutex<Option<String>>>, text: Option<String>| {
            if let Ok(mut slot) = gui_error.lock() {
                *slot = text;
            }
        };
        loop {
            if SHUTDOWN.load(Ordering::SeqCst) {
                if let Some(gui) = gui.take() {
                    stop_gui_child(gui);
                }
                return;
            }
            if let Some(child) = gui.as_ref() {
                if child.exited.load(Ordering::SeqCst) {
                    let secondary = gui_exit_is_secondary(
                        child.exited_ok.load(Ordering::SeqCst),
                        child.spawned.elapsed(),
                    );
                    let done = gui.take().expect("child present");
                    drop(done);
                    if secondary {
                        externally_owned_for = attempt_for.clone();
                        report(&gui_error, None);
                    } else {
                        report(
                            &gui_error,
                            Some("the GUI process ended; restarting it".to_string()),
                        );
                        next_attempt = Instant::now() + GUI_RELAUNCH_BACKOFF;
                    }
                }
            }
            // The launch key is the served unit, or the pending mismatch
            // unit while a startup question blocks serving: the GUI
            // presents that dialog, so it must appear before adoption
            // completes. An automatic answer clears the question and the
            // served key takes over without a second launch for the
            // same unit.
            let mut current = served
                .read()
                .map(|device| device.name.clone())
                .unwrap_or_default();
            let pending_key = mismatch
                .current()
                .map(|pending| format!("mismatch:{}", pending.unit_key));
            if current.is_empty() {
                if let Some(key) = &pending_key {
                    current = key.clone();
                }
            }
            // A mismatch that pends while the GUI already runs hidden
            // shows its window once, through a secondary launch.
            if let Some(key) = &pending_key {
                if shown_for.as_deref() != Some(key.as_str()) {
                    shown_for = Some(key.clone());
                    if gui.is_some() || externally_owned_for == *key {
                        if let Ok(child) = spawn_gui_child(simulated, false) {
                            drop(child);
                        }
                    }
                }
            } else {
                shown_for = None;
            }
            let due = gui.is_none()
                && externally_owned_for != current
                && gui_relaunch_due(&attempt_for, &current, next_attempt, Instant::now());
            if due {
                let show = totalcontrol_core::tray_config::show_gui_enabled(
                    &totalcontrol_core::tray_config::load(),
                );
                let minimized = !show && pending_key.is_none();
                attempt_for = current.clone();
                match spawn_gui_child(simulated, minimized) {
                    Ok(child) => {
                        gui = Some(child);
                        report(&gui_error, None);
                    }
                    Err(error) => {
                        report(&gui_error, Some(error));
                        next_attempt = Instant::now() + GUI_RELAUNCH_BACKOFF;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    })
}

/// Save TCS-state at most once a minute, immediately on a client
/// disconnect, and one last time on shutdown.
/// One open unit: its backend, the name the Remote client sees, and the
/// state file it is persisted to.
struct Opened {
    backend: Box<dyn Backend>,
    served_name: String,
    state_path: Option<PathBuf>,
    presence: Option<UnitPresence>,
    /// A post-write difference the unit still reports.  TCS serves the unit
    /// and shows this warning instead of claiming a silent sync.
    sync_error: Option<String>,
}

/// The identity of a unit TCS can serve, by served profile.  The
/// UC/UCX keep the core `DeviceIdentity`; the Babyface-classic and the
/// Babyface Pro have no core transport model, so their identity is
/// their serial alone.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ServedIdentity {
    Fireface(totalcontrol_core::fireface::device::DeviceIdentity),
    BabyfaceClassic { serial: String },
    BabyfacePro { serial: String },
    Packed {
        serial: String,
        profile: totalcontrol_core::profile::ProfileId,
    },
}

impl ServedIdentity {
    fn serial(&self) -> &str {
        match self {
            ServedIdentity::Fireface(identity) => &identity.serial,
            ServedIdentity::BabyfaceClassic { serial } => serial,
            ServedIdentity::BabyfacePro { serial } => serial,
            ServedIdentity::Packed { serial, .. } => serial,
        }
    }

    /// The canonical model name (`Model::name` for a Fireface, the
    /// profile's model name for the Babyface-classic).
    fn model_name(&self) -> String {
        match self {
            ServedIdentity::Fireface(identity) => identity.model.name().to_string(),
            ServedIdentity::BabyfaceClassic { .. } => totalcontrol_core::profiles::profile(
                totalcontrol_core::profile::ProfileId::BabyfaceClassic,
            )
            .model_name
            .to_string(),
            ServedIdentity::BabyfacePro { .. } => totalcontrol_core::profiles::profile(
                totalcontrol_core::profile::ProfileId::BabyfacePro,
            )
            .model_name
            .to_string(),
            ServedIdentity::Packed { profile, .. } => {
                totalcontrol_core::profiles::profile(*profile).model_name.to_string()
            }
        }
    }

    /// The served profile's label.
    fn profile_label(&self) -> &'static str {
        match self {
            ServedIdentity::Fireface(identity) => identity.model.profile_id().label(),
            ServedIdentity::BabyfaceClassic { .. } => {
                totalcontrol_core::profile::ProfileId::BabyfaceClassic.label()
            }
            ServedIdentity::BabyfacePro { .. } => {
                totalcontrol_core::profile::ProfileId::BabyfacePro.label()
            }
            ServedIdentity::Packed { profile, .. } => profile.label(),
        }
    }

    /// The `--model` switch argument naming this identity.
    fn switch_model(&self) -> &'static str {
        match self {
            ServedIdentity::Fireface(identity) => match identity.model {
                totalcontrol_core::fireface::device::Model::Uc => "uc",
                totalcontrol_core::fireface::device::Model::Ucx => "ucx",
            },
            ServedIdentity::BabyfaceClassic { .. } => "babyface-classic",
            ServedIdentity::BabyfacePro { .. } => "babyface-pro",
            ServedIdentity::Packed { .. } => "packed",
        }
    }
}

/// The ground-truth identity of one held unit.
#[derive(Clone, Debug)]
struct UnitPresence {
    card: i32,
    identity: ServedIdentity,
}

/// Whether a unit's ground-truth identity still matches the held unit.
fn unit_present(unit: &UnitPresence) -> bool {
    let base = PathBuf::from(format!("/sys/class/sound/card{}", unit.card));
    if !base.is_dir() {
        return false;
    }
    let serial = std::fs::read_to_string(base.join("device/../serial"))
        .map(|serial| serial.trim().to_string())
        .unwrap_or_default();
    let product = std::fs::read_to_string(base.join("device/uevent"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("PRODUCT="))
                .and_then(|value| value.split('/').nth(1))
                .and_then(|value| u32::from_str_radix(value, 16).ok())
        })
        .unwrap_or(0);
    identity_matches(&unit.identity, &serial, product)
}

/// Match a serial and product id against a unit identity.
///
/// A non-empty serial is the stable identity. The product id is the fallback
/// for a unit that reports no serial.
fn identity_matches(identity: &ServedIdentity, serial: &str, product: u32) -> bool {
    if !identity.serial().is_empty() {
        return identity.serial() == serial;
    }
    match identity {
        ServedIdentity::Fireface(identity) => match identity.model {
            totalcontrol_core::fireface::device::Model::Uc => {
                totalcontrol_core::fireface::abi::is_uc(product)
            }
            totalcontrol_core::fireface::device::Model::Ucx => {
                totalcontrol_core::fireface::abi::is_ucx(product)
            }
        },
        ServedIdentity::BabyfaceClassic { .. } => {
            totalcontrol_core::fireface::abi::is_babyface_classic(product)
        }
        ServedIdentity::BabyfacePro { .. } => {
            totalcontrol_core::fireface::abi::is_babyface_pro(product)
        }
        // The packed classes' USB product table is not yet known;
        // the held unit's own card is the ground truth (its product
        // is by construction none of the wire-protocol classes).
        ServedIdentity::Packed { .. } => {
            !totalcontrol_core::fireface::abi::is_uc(product)
                && !totalcontrol_core::fireface::abi::is_ucx(product)
                && !totalcontrol_core::fireface::abi::is_babyface_classic(product)
                && !totalcontrol_core::fireface::abi::is_babyface_pro(product)
        }
    }
}

/// Whether an open failure is an invalid command line, not a missing unit.
fn is_config_error(error: &str) -> bool {
    error.contains("unknown device")
        || error.contains("unknown Fireface model")
        || error.contains("a serial needs a concrete")
        || error.contains("does not match the opened unit")
}

/// Open a core unit and load its state.  The same path serves startup and a
/// switch, so both reach the same verified state.
/// Build the default TCS-state for a served profile without touching
/// a unit.
fn default_state_blob(
    profile: totalcontrol_core::profile::ProfileId,
) -> Result<Vec<u8>, String> {
    let mock = totalcontrol_core::mock::MockDevice::open_for_profile(profile)
        .map_err(|error| error.to_string())?;
    let mut backend = totalcontrol::core_backend::CoreBackend::new(mock);
    apply_default_state(&mut backend);
    Ok(backend.persist_live_state())
}

/// Re-apply the device-owned audio settings after the driver has connected.
///
/// The kernel driver is transport-only: it no longer writes the options word
/// or the reference-level word at connect.  The TCS device section owns those
/// values.  The device is read at open, so this writes the same values back
/// and keeps the app the single writer of the settings.
fn apply_device_settings(backend: &mut dyn Backend) -> Result<(), String> {
    let snapshot = backend
        .audio_snapshot()
        .ok_or_else(|| "the device has no audio snapshot".to_string())?;
    let model = snapshot
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Exact profile resolution (generic-audit U7): the class split is
    // the UC profile ids, never a substring of the model name — a
    // substring test also matched "Fireface UC II".
    let is_uc = totalcontrol_core::profiles::by_model_name(model).is_some_and(|profile| {
        matches!(
            profile.id,
            totalcontrol_core::profile::ProfileId::UcPc
                | totalcontrol_core::profile::ProfileId::UcAp
        )
    });
    // The Babyface-classic's device section is the clock source only:
    // it has no reference levels, word-clock or optical-out settings,
    // and its setters for those return unsupported.  Re-applying the
    // snapshot's other keys would surface a spurious sync error.
    let is_babyface_classic =
        totalcontrol_core::profiles::by_model_name(model).is_some_and(|profile| {
            matches!(
                profile.id,
                totalcontrol_core::profile::ProfileId::BabyfaceClassic
                    | totalcontrol_core::profile::ProfileId::BabyfacePro
            )
        });
    if is_babyface_classic {
        let mut change = serde_json::Map::new();
        if let Some(value) = snapshot.get("clock_source") {
            if !value.is_null() {
                change.insert("clock_source".to_string(), value.clone());
            }
        }
        if change.is_empty() {
            return Ok(());
        }
        return backend
            .apply_audio(&Value::Object(change))
            .map(|_| ())
            .map_err(|error| error.to_string());
    }
    let mut change = serde_json::Map::new();
    for key in [
        "clock_source",
        "word_clock_termination",
        "standalone_midi",
        "word_clock_single_speed",
        "spdif_professional",
        "optical_out_spdif",
    ] {
        if let Some(value) = snapshot.get(key) {
            if !value.is_null() {
                change.insert(key.to_string(), value.clone());
            }
        }
    }
    if !is_uc {
        if let Some(value) = snapshot.get("eq_for_record") {
            if !value.is_null() {
                change.insert("eq_for_record".to_string(), value.clone());
            }
        }
    }
    let line_in = if is_uc {
        "line_in_ref"
    } else {
        "line_in_ref_58"
    };
    for key in [line_in, "line_out_ref", "phones_ref"] {
        if let Some(value) = snapshot.get(key) {
            if !value.is_null() {
                change.insert(key.to_string(), value.clone());
            }
        }
    }
    if change.is_empty() {
        return Ok(());
    }
    backend
        .apply_audio(&Value::Object(change))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Load the document the startup choice selected.
///
/// A failed or unconfirmed load rolls the device back to the pre-choice
/// document before the error propagates: the unit must not be left
/// holding a half-applied adoption while the supervisor retries.
fn load_chosen(
    backend: &mut dyn Backend,
    document: &[u8],
    rollback: &[u8],
) -> Result<Vec<totalcontrol_link::record::Record>, String> {
    let fail = |backend: &mut dyn Backend, error: String| {
        log::warn!("startup load failed ({error}); restoring the pre-choice document");
        if let Err(rollback_error) = backend.load_live_state(rollback) {
            log::warn!("pre-choice rollback also failed: {rollback_error}");
        }
        Err(error)
    };
    match backend.load_live_state(document) {
        Ok(changed) => match load_clean(&*backend) {
            Ok(()) => Ok(changed),
            Err(error) => fail(backend, error),
        },
        Err(error) => fail(backend, error),
    }
}

/// Reject a load whose device plan did not complete.
fn load_clean(backend: &dyn Backend) -> Result<(), String> {
    match backend.load_failure() {
        Some(key) => Err(format!(
            "state load device plan failed at {key:02x?}; the requested state was not applied"
        )),
        None => Ok(()),
    }
}

/// Wait for the pending question's answer, watching unit presence, a
/// cleared question and shutdown. The unit disappearing twice in a row
/// clears the question and fails. Shutdown clears the question and
/// fails, so a stop request can break a pending mismatch wait.
fn wait_pending_answer(
    mismatch: &MismatchSlot,
    presence: Option<&UnitPresence>,
    shutdown: &AtomicBool,
) -> Result<Answer, String> {
    let mut misses = 0u8;
    loop {
        if shutdown.load(Ordering::SeqCst) {
            mismatch.clear();
            return Err("shutdown while the startup mismatch was pending".into());
        }
        if let Some(answer) = mismatch.wait_answer(Duration::from_millis(250)) {
            return Ok(answer);
        }
        if !mismatch.is_pending() {
            return Err("the startup mismatch question was cleared while pending".into());
        }
        if let Some(presence) = presence {
            if unit_present(presence) {
                misses = 0;
            } else {
                misses = misses.saturating_add(1);
                if misses >= 2 {
                    mismatch.clear();
                    return Err(
                        "the unit disappeared while the startup mismatch was pending".into(),
                    );
                }
            }
        }
    }
}

/// Offer the device-settings group and apply the answer.
///
/// The mixer has no readback and is always written from TCS-state; only
/// the device-settings group (options word, switches, references) is
/// compared. The unit's single startup policy answers without asking.
#[allow(clippy::too_many_arguments)]
fn apply_settings_choice(
    comparison: &mut SettingsComparison,
    mismatch: &MismatchSlot,
    presence: Option<&UnitPresence>,
    shutdown: &AtomicBool,
    policy: StartupSync,
    unit_key: &str,
    model_name: &str,
    serial: &str,
    settings: &Arc<Mutex<TcsSettings>>,
) -> Result<bool, String> {
    let items = comparison.differences();
    if items.is_empty() {
        return Ok(false);
    }
    log_items(MismatchGroup::DeviceSettings, &items);
    match policy.effective() {
        StartupSync::TotalControl => {
            info!(
                "startup mismatch: {} {} difference(s); writing TCS-state",
                items.len(),
                MismatchGroup::DeviceSettings.id()
            );
            return Ok(false);
        }
        _ => {}
    }
    let count = items.len();
    let pending = PendingMismatch::new(
        model_name.to_string(),
        serial.to_string(),
        unit_key.to_string(),
        items
            .into_iter()
            .map(|text| MismatchItem {
                group: MismatchGroup::DeviceSettings,
                text,
            })
            .collect(),
    );
    mismatch.publish(pending);
    info!(
        "startup mismatch: {} {} difference(s)",
        count,
        MismatchGroup::DeviceSettings.id()
    );
    let mut adopted = false;
    match wait_pending_answer(mismatch, presence, shutdown)? {
        Answer::Device => {
            comparison.apply_device();
            adopted = true;
        }
        Answer::AlwaysTotalControl => {
            if let Ok(mut settings) = settings.lock() {
                settings.set_policy(unit_key, StartupSync::TotalControl);
                if let Err(error) = settings.save() {
                    log::warn!("tcs settings write failed: {error}");
                }
            }
        }
        Answer::TotalControl => {}
    }
    Ok(adopted)
}

/// Offer the two dump comparison groups and apply the answers.
///
/// The channel group comes first because it settles the input link state,
/// which decides how the device stores each mixer send.  A stored policy
/// answers the group without publishing a question.
#[allow(clippy::too_many_arguments)]
fn apply_dump_choice(
    comparison: &mut DumpComparison,
    mismatch: &MismatchSlot,
    presence: Option<&UnitPresence>,
    shutdown: &AtomicBool,
    policy: StartupSync,
    unit_key: &str,
    model_name: &str,
    serial: &str,
    settings: &Arc<Mutex<TcsSettings>>,
) -> Result<(bool, Option<Vec<u8>>), String> {
    let mut adopted = false;
    let mut after_channel_group: Option<Vec<u8>> = None;
    // One persisted policy covers both groups: the host answer or ask.
    // The policy is snapshotted before any dialog answer, so an
    // always-answer in the channel dialog never suppresses the mixer
    // question in this same start.
    let policy = policy.effective();
    // The channel/FX group settles the input link state, which decides how
    // the device stores each mixer send.  The mixer group then compares the
    // stored input records with the typed cell store.
    for group in [MismatchGroup::ChannelFx, MismatchGroup::Mixer] {
        let items = match group {
            MismatchGroup::ChannelFx => comparison.channel_differences(),
            MismatchGroup::Mixer => comparison.mixer_differences(),
            MismatchGroup::DeviceSettings => Vec::new(),
        };
        if items.is_empty() {
            continue;
        }
        log_items(group, &items);
        match policy {
            StartupSync::TotalControl => {
                info!(
                    "startup mismatch: {} {} difference(s); writing TCS-state",
                    items.len(),
                    group.id()
                );
                continue;
            }
            _ => {}
        }
        let count = items.len();
        let pending = PendingMismatch::new(
            model_name.to_string(),
            serial.to_string(),
            unit_key.to_string(),
            items
                .into_iter()
                .map(|text| MismatchItem { group, text })
                .collect(),
        );
        mismatch.publish(pending);
        info!("startup mismatch: {} {} difference(s)", count, group.id());
        let answer = wait_pending_answer(mismatch, presence, shutdown)?;
        match answer {
            Answer::Device => {
                match group {
                    MismatchGroup::ChannelFx => comparison.apply_channel_device(),
                    MismatchGroup::Mixer => comparison.apply_mixer_device(),
                    MismatchGroup::DeviceSettings => {}
                }
                adopted = true;
                // The channel answer is its own undo step when a mixer
                // group follows: snapshot the document between answers
                // so the first undo reverts only the mixer adoption.
                if group == MismatchGroup::ChannelFx
                    && !comparison.mixer_differences().is_empty()
                {
                    after_channel_group = comparison.document().ok();
                }
            }
            Answer::AlwaysTotalControl => {
                if let Ok(mut settings) = settings.lock() {
                    settings.set_policy(unit_key, StartupSync::TotalControl);
                    if let Err(error) = settings.save() {
                        log::warn!("tcs settings write failed: {error}");
                    }
                }
            }
            Answer::TotalControl => {}
        }
    }
    Ok((adopted, after_channel_group))
}

/// The differences a fresh dump still reports after a chosen state was
/// written.
///
/// `Ok(None)` means the backend has no dump to compare, or the fresh dump
/// confirms the chosen state cleanly. `Ok(Some(items))` is a remaining
/// difference. `Err(text)` means the chosen write could not be confirmed:
/// the confirmation capture failed, the dump was incomplete, or the
/// comparison could not be built. An unconfirmed write is reported as a
/// sync error, never served as clean.
fn dump_remaining(
    backend: &mut dyn Backend,
    profile: totalcontrol_core::profile::ProfileId,
) -> Result<Option<Vec<String>>, String> {
    let (fresh, complete) = match backend.capture_pre_connect() {
        Ok(Some(captured)) => captured,
        Ok(None) => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the confirmation state dump could not be captured after the chosen write: {error}"
            ));
        }
    };
    if !complete {
        return Err(format!(
            "the confirmation state dump was incomplete ({} words); the unit state after the chosen write could not be verified",
            fresh.words.len()
        ));
    }
    let document = backend.persist_live_state();
    let mut comparison = DumpComparison::new_with_decoded(profile, &document, fresh).map_err(|error| {
        format!(
            "the confirmation comparison could not be built after the chosen write: {error}"
        )
    })?;
    let items = comparison.remaining();
    if items.is_empty() {
        Ok(None)
    } else {
        Ok(Some(items))
    }
}

#[allow(clippy::too_many_arguments)]
fn open_core_unit(
    kind: &str,
    model: Option<&str>,
    serial: Option<&str>,
    device_override: Option<&str>,
    extra_path: Option<&Path>,
    seed: Option<&Path>,
    mismatch: &MismatchSlot,
    settings: &Arc<Mutex<TcsSettings>>,
    reset_balance_pan: bool,
    link_rev: bool,
    link_rev_main: bool,
    ephemeral: bool,
) -> Result<Opened, String> {
    if kind == "mock" && ephemeral {
        // The mock unit: default state every time, nothing persisted,
        // no startup comparison. Switching away discards it whole.
        let device = CoreDevice::open_identity(kind, model, None)
            .map_err(|error| format!("cannot open {kind}: {error}"))?;
        let served_name = device.default_name();
        let backend = if reset_balance_pan || !link_rev || link_rev_main {
            let mut backend = device.backend();
            if reset_balance_pan {
                backend.set_reset_balance_pan(true);
            }
            if !link_rev {
                backend.set_link_rev(false);
            }
            if link_rev_main {
                backend.set_link_rev_main(true);
            }
            backend
        } else {
            device.backend()
        };
        return Ok(Opened {
            backend,
            served_name,
            state_path: None,
            presence: None,
            sync_error: None,
        });
    }
    let mut device = CoreDevice::open_identity(kind, model, serial)
        .map_err(|error| format!("cannot open {kind}: {error}"))?;
    info!("device: {kind}");
    let opened_name = device.default_name();
    let unit_key = device.unit_key();
    let unit_profile = device.profile_id().ok_or_else(|| {
        format!("unsupported unit profile for {kind}")
    })?;
    // The startup flow branches on the profile class's declared
    // capture transfer, never on a model or product name.
    let startup_capture = unit_profile.startup_capture();
    let dump_path_taken = matches!(
        startup_capture,
        totalcontrol_core::profile::StartupCapture::WordDump(_)
    );
    let settings_path_declared = matches!(
        startup_capture,
        totalcontrol_core::profile::StartupCapture::DeviceSettings
    );
    let state_path = totalcontrol_core::workspace::state_path(&unit_key);
    // The pre-connect capture is the first thing after the open and before
    // any state write.  A word-dump class is asked for its stored state here.
    let pre_connect = device.capture_pre_connect()?;
    // An attempted-but-incomplete dump differs from an unsupported
    // capture (mock backend): only the former may abort a default write.
    let (pre_connect, dump_incomplete) = match pre_connect {
        Some((decoded, true)) => (Some(decoded), false),
        Some((_, false)) => {
            log::warn!(
                "the startup state dump was incomplete; the startup comparison is skipped"
            );
            (None, true)
        }
        None => (None, false),
    };
    // A device-settings class's group is captured before any write,
    // like the dump above. A failed or short read aborts the open: the
    // startup comparison must never run on partial settings, and the
    // saved state is not written over a unit whose settings are unknown.
    let settings_snapshot = if settings_path_declared {
        match device.capture_device_settings()? {
            Some(snapshot) => Some(snapshot),
            None => {
                return Err(
                    "the device settings could not be read before connecting".into(),
                );
            }
        }
    } else {
        None
    };
    if let Some(decoded) = &pre_connect {
        if decoded.decoder == totalcontrol_core::profile::DumpDecoder::UcxUfx {
            let dump = decoded.ucx_dump();
            info!(
                "stored input mix: {} record(s) {:?}",
                dump.stored_input_mix().len(),
                dump.stored_input_mix()
            );
        } else {
            info!(
                "decoded startup dump: {} word(s), {} matrix record(s)",
                decoded.words.len(),
                decoded.matrix.len()
            );
        }
    }
    let extra = extra_path
        .and_then(|path| std::fs::read(path).ok())
        .map(|blob| {
            // The profile supplies the block 3 and block 5 records that the
            // serializer does not model: static settings, names and preset
            // payload.  Values already emitted from the model or the live
            // state win.
            totalcontrol::record::decode_records(&blob)
                .into_iter()
                .filter(|(key, _)| {
                    let element = key[2] as u16 | (key[3] as u16) << 8;
                    matches!((element >> 12) & 0x7, 3 | 5)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    info!("profile: {} extra record(s)", extra.len());
    let presence = match &device {
        CoreDevice::Mock(_) => None,
        #[cfg(feature = "alsa")]
        CoreDevice::Fireface(device) => Some(UnitPresence {
            card: device.info().card,
            identity: ServedIdentity::Fireface(device.identity()),
        }),
        #[cfg(feature = "alsa")]
        CoreDevice::BabyfaceClassic(device) => Some(UnitPresence {
            card: device.card(),
            identity: match device.profile_id() {
                Some(totalcontrol_core::profile::ProfileId::BabyfacePro) => {
                    ServedIdentity::BabyfacePro {
                        serial: device.serial().unwrap_or_default().to_string(),
                    }
                }
                _ => ServedIdentity::BabyfaceClassic {
                    serial: device.serial().unwrap_or_default().to_string(),
                },
            },
        }),
        #[cfg(feature = "alsa")]
        CoreDevice::Packed(device) => Some(UnitPresence {
            card: device.card(),
            identity: ServedIdentity::Packed {
                serial: device.serial_number().unwrap_or_default().to_string(),
                profile: device.profile_id().unwrap_or(
                    totalcontrol_core::profile::ProfileId::UcxIi,
                ),
            },
        }),
    };
    let served_name = match (device_override, presence.is_some()) {
        (Some(name), true) if name != opened_name => {
            return Err(format!(
                "--device {name} does not match the opened unit {opened_name}"
            ));
        }
        (Some(name), _) => name.to_string(),
        (None, _) => opened_name.clone(),
    };
    let legacy_paths = [
        legacy_state_path(&served_name),
        legacy_state_path(&opened_name),
        legacy_state_path(&unit_key),
    ];
    let (mut blob, mut source) = if let Some(seed) = seed {
        let blob = std::fs::read(seed).map_err(|error| {
            format!(
                "cannot read state {}: {error}\nPass --state <blob> to seed the daemon state.",
                seed.display()
            )
        })?;
        (blob, StateSource::Seed(seed.to_path_buf()))
    } else if state_path.is_file() {
        let blob = std::fs::read(&state_path).map_err(|error| {
            format!("cannot read state {}: {error}", state_path.display())
        })?;
        if looks_like_state_document(&blob) {
            (blob, StateSource::Current)
        } else {
            log::warn!(
                "state: {} is not a TCS-state document; using the default TCS-state",
                state_path.display()
            );
            (default_state_blob(unit_profile)?, StateSource::Default)
        }
    } else if let Some(path) = legacy_paths
        .iter()
        .find(|path| **path != state_path && path.is_file())
        .cloned()
    {
        let blob = std::fs::read(&path)
            .map_err(|error| format!("cannot read state {}: {error}", path.display()))?;
        (blob, StateSource::Legacy(path))
    } else {
        (default_state_blob(unit_profile)?, StateSource::Default)
    };
    let mut backend = device.backend_with(extra.clone());
    if reset_balance_pan {
        backend.set_reset_balance_pan(true);
    }
    if !link_rev {
        backend.set_link_rev(false);
    }
    if link_rev_main {
        backend.set_link_rev_main(true);
    }
    let mut recovered = false;
    let mut adopted = false;
    let mut sync_error = None;
    // A device write that was not confirmed. The persisted TCS-state
    // would then hold requested rather than actual device state, so the
    // startup save is skipped while the difference stays visible.
    let mut write_failed = false;
    // The settings-class chosen scene, for the post-write comparison.
    let mut settings_chosen_scene: Option<totalcontrol_core::Scene> = None;
    let settings_path_taken = settings_snapshot.is_some();
    let changed = if dump_path_taken {
        loop {
            let comparison = match pre_connect.clone() {
                Some(decoded) => {
                    DumpComparison::new_with_decoded(unit_profile, &blob, decoded)
                }
                None => DumpComparison::new(unit_profile, &blob),
            };
            match comparison {
                Ok(mut comparison) => {
                    if pre_connect.is_some() {
                        let policy = settings
                            .lock()
                            .ok()
                            .map(|settings| settings.policy(&unit_key))
                            .unwrap_or_default();
                        let serial_text = presence
                            .as_ref()
                            .map(|presence| presence.identity.serial().to_string())
                            .unwrap_or_default();
                        // The pre-choice document carries the seed-only
                        // dump adoptions (links, effects, live leaves) but
                        // no answer yet. Seeding the journal with it keeps
                        // those adoptions out of undo: undoing the choice
                        // must not revert device state the dialog never
                        // offered.
                        let seeded = comparison.document().unwrap_or_else(|_| blob.clone());
                        let (adopted_choice, after_channel_group) = apply_dump_choice(
                            &mut comparison,
                            mismatch,
                            presence.as_ref(),
                            &SHUTDOWN,
                            policy,
                            &unit_key,
                            &opened_name,
                            &serial_text,
                            settings,
                        )?;
                        adopted = adopted_choice;
                        let document = comparison.document()?;
                        // Seed from the dump before the load: the chosen
                        // document establishes the postcondition over the
                        // seeded model. Seeding after the load would
                        // overwrite the chosen levels with pre-write dump
                        // values in the model, the comparison and the
                        // persisted TCS-state.
                        backend.reseed_dump_volumes();
                        let changed = load_chosen(&mut *backend, &document, &blob)?;
                        // The first undo must reach the pre-choice
                        // document, not the fresh backend the load
                        // journaled. A channel-group adoption adds its
                        // own step behind the mixer adoption.
                        match &after_channel_group {
                            Some(after) => {
                                backend.journal_seed_startup_groups(&[&seeded, after])
                            }
                            None => backend.journal_seed_startup(&seeded),
                        }
                        break changed;
                    }
                    // No dump: the unit has no readable state to compare.
                    // A loaded TCS-state is written, as on every other path.
                    // The default state is never written without a
                    // comparison: abort and let the retry capture again.
                    if dump_incomplete && matches!(source, StateSource::Default) {
                        return Err(format!(
                            "the startup dump for {opened_name} is incomplete \
                             and no TCS-state exists; refusing to write the \
                             default state without a comparison"
                        ));
                    }
                    backend.reseed_dump_volumes();
                    let changed = backend.load_live_state(&blob)?;
                    load_clean(&*backend)?;
                    break changed;
                }
                Err(error) if seed.is_none() && !recovered => {
                    log::warn!(
                        "state: {} could not be loaded: {error}; using the default TCS-state",
                        source.label()
                    );
                    blob = default_state_blob(unit_profile)?;
                    source = StateSource::Default;
                    recovered = true;
                }
                Err(error) if seed.is_some() => {
                    return Err(format!(
                        "cannot load state {}: {error}",
                        seed.expect("seed is present").display()
                    ));
                }
                Err(error) => {
                    return Err(format!(
                        "cannot load the default TCS-state for {opened_name}: {error}"
                    ));
                }
            }
        }
    } else if settings_snapshot.is_some() {
        // This capture kind has no mixer readback; its device-settings
        // group is the startup comparison. The chosen document
        // (TCS-state or adopted device settings) is then loaded through
        // the same transition as every other start. A comparison build
        // failure aborts the open with no device write and no file change.
        let snapshot = settings_snapshot.expect("settings snapshot captured above");
        let mut comparison = SettingsComparison::new(unit_profile, &blob, snapshot).map_err(|error| {
            format!("cannot load state from {}: {error}", source.label())
        })?;
        let policy = settings
            .lock()
            .ok()
            .map(|settings| settings.policy(&unit_key))
            .unwrap_or_default();
        let serial_text = presence
            .as_ref()
            .map(|presence| presence.identity.serial().to_string())
            .unwrap_or_default();
        // Drained front-panel gains are adopted into the comparison
        // before any answer; the seeded pre-choice document carries
        // them, so undoing the settings choice keeps them.
        let seeded = comparison.document().unwrap_or_else(|_| blob.clone());
        adopted = apply_settings_choice(
            &mut comparison,
            mismatch,
            presence.as_ref(),
            &SHUTDOWN,
            policy,
            &unit_key,
            &opened_name,
            &serial_text,
            settings,
        )?;
        settings_chosen_scene = Some(comparison.scene().clone());
        let document = comparison.document()?;
        let changed = load_chosen(&mut *backend, &document, &blob)?;
        backend.journal_seed_startup(&seeded);
        changed
    } else {
        // Capture-less profiles: no readback and
        // no startup comparison exists.  The loaded TCS-state (saved,
        // seed or default) is realised by the full-mixer write below,
        // which is also what arms the classic backend.
        backend.reseed_dump_volumes();
        match backend.load_live_state(&blob) {
            Ok(changed) => {
                load_clean(&*backend)?;
                changed
            }
            Err(error) => {
                // A load failure aborts the open. Falling back to the
                // default TCS-state here would write Total Reset to the
                // unit and replace the saved state file after what may
                // be a transient device read error (for example a short
                // 0x17 read). The file stays untouched; the supervisor
                // retries the open.
                return Err(format!(
                    "cannot load state from {}: {error}",
                    source.label()
                ));
            }
        }
    };
    info!(
        "state: {} changed record(s) from {}",
        changed.len(),
        source.label()
    );
    let write_outcome = backend.write_full_mixer();
    if !matches!(
        write_outcome,
        totalcontrol::mixer_model::WriteOutcome::Acked
            | totalcontrol::mixer_model::WriteOutcome::Confirmed
    ) {
        write_failed = true;
        sync_error = Some(format!(
            "the full mixer write was not acknowledged: {write_outcome:?}"
        ));
    }
    // The control-I/O writer is asynchronous.  Confirm the device holds the
    // queued state before comparing it or advertising it.
    if let Err(error) = backend.flush_writes() {
        write_failed = true;
        let text = format!("control-I/O writes did not drain: {error}");
        log::warn!("{text}");
        if sync_error.is_none() {
            sync_error = Some(text);
        }
    }
    // The driver no longer writes the device-owned options or reference
    // levels.  Re-apply the TCS device section after the driver has connected.
    if let Err(error) = apply_device_settings(&mut *backend) {
        // Not a save blocker: this writes back the values read from the
        // device at open, so the persisted device section stays truthful
        // even when a backend rejects the write-back. A following flush
        // failure (writes queued but not drained) does block the save.
        let text = format!("device settings re-apply failed: {error}");
        warn!("{text}");
        if sync_error.is_none() {
            sync_error = Some(text);
        }
    }
    if let Err(error) = backend.flush_writes() {
        write_failed = true;
        let text = format!("device settings writes did not drain: {error}");
        warn!("{text}");
        if sync_error.is_none() {
            sync_error = Some(text);
        }
    }
    if settings_path_taken && sync_error.is_none()
    {
        // Confirm the device settings the chosen document claims: re-read
        // the group and compare it with the chosen scene. An unreadable
        // group counts as unconfirmed, like a failed write.
        match backend.capture_device_settings() {
            Ok(Some(fresh)) => {
                if let Some(scene) = &settings_chosen_scene {
                    let remaining = fresh.device_setting_differences(scene);
                    if !remaining.is_empty() {
                        let text = format!(
                            "the unit device settings still differ from TCS-state after the chosen write:\n{}",
                            remaining.join("\n")
                        );
                        log::warn!("{text}");
                        sync_error = Some(text);
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                write_failed = true;
                let text = format!(
                    "device settings could not be re-read after applying: {error}"
                );
                log::warn!("{text}");
                if sync_error.is_none() {
                    sync_error = Some(text);
                }
            }
        }
    }
    if dump_path_taken && sync_error.is_none()
    {
        match dump_remaining(&mut *backend, unit_profile) {
            Ok(Some(remaining)) => {
                let text = format!(
                    "the unit still differs from TCS-state after the chosen write:\n{}",
                    remaining.join("\n")
                );
                log::warn!("{text}");
                sync_error = Some(text);
            }
            Ok(None) => {}
            Err(text) => {
                // An incomplete or failed confirmation dump leaves the
                // chosen write unconfirmed, like a failed re-read: the
                // difference stays visible and the startup save is
                // skipped below.
                write_failed = true;
                log::warn!("{text}");
                sync_error = Some(text);
            }
        }
    }
    if write_failed {
        log::warn!(
            "state: not saving {} because device writes were not confirmed",
            state_path.display()
        );
    } else if source.needs_write()
        || recovered
        || adopted
        || dump_path_taken
    {
        match write_state_atomic(&state_path, &backend.persist_live_state()) {
            Ok(()) => info!("state: wrote {}", state_path.display()),
            Err(error) => log::warn!("state write failed: {error}"),
        }
    }
    Ok(Opened {
        backend,
        served_name,
        state_path: Some(state_path),
        presence,
        sync_error,
    })
}

/// A new device id, so a client reloads the state when the unit changes.
fn new_device_id() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
        .max(1)
}

/// Replace the served unit under the live listeners.
/// One ownership transition at a time.
struct TransitionGuard<'a>(&'a AtomicBool);

impl Drop for TransitionGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn begin_transition(switching: &AtomicBool) -> Result<TransitionGuard<'_>, String> {
    switching
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| "a unit transition is already in progress".to_string())?;
    Ok(TransitionGuard(switching))
}

#[allow(clippy::too_many_arguments)]
fn switch_unit(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    served: &Arc<RwLock<Device>>,
    state_path: &Arc<Mutex<Option<PathBuf>>>,
    session_epoch: &AtomicU64,
    remote: &Arc<Mutex<RemoteSessions>>,
    control: &Arc<Mutex<http::ControlRegistry>>,
    presence: &Arc<Mutex<Option<UnitPresence>>>,
    present: &Arc<AtomicBool>,
    switching: &Arc<AtomicBool>,
    mismatch: &MismatchSlot,
    settings: &Arc<Mutex<TcsSettings>>,
    sync_error: &Arc<Mutex<Option<String>>>,
    kind: &str,
    extra: Option<&Path>,
    model: &str,
    serial: Option<&str>,
    served_mock: &Arc<AtomicBool>,
) -> Result<(), String> {
    let _guard = begin_transition(switching)?;
    // Model "mock" selects the synthetic unit TCS serves in place of
    // hardware. It is a served unit like any other: selected until an
    // explicit switch, and its state is never persisted.
    let is_mock_switch = model == "mock";
    let (effective_kind, effective_model) = if is_mock_switch {
        ("mock", "ucx")
    } else {
        (kind, model)
    };

    // An ownership transition never advertises the old unit.  The client
    // sees the transition as a close and reconnects to the new identity.
    let was_held = presence
        .lock()
        .ok()
        .and_then(|presence| presence.clone())
        .is_some();
    let was_present = {
        let _device = served
            .write()
            .map_err(|_| "the device lock is poisoned".to_string())?;
        let was_present = present.swap(false, Ordering::SeqCst);
        if was_held {
            // Save the outgoing unit before its device is released, even
            // when it was held for a pending comparison and never
            // advertised.
            let outgoing = state_path
                .lock()
                .map_err(|_| "the state path lock is poisoned".to_string())?
                .clone();
            if let Some(path) = outgoing {
                let blob = backend
                    .lock()
                    .map_err(|_| "the device lock is poisoned".to_string())?
                    .persist_live_state();
                write_state_atomic(&path, &blob)
                    .map_err(|error| format!("cannot save the state: {error}"))?;
            }
        }
        was_present
    };
    mismatch.clear();
    // Close every session before the identity changes.  The UDP loop sees the
    // new epoch, sends `0x11` and drops the datagram that raced the switch.
    let epoch = session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut remote) = remote.lock() {
        remote.reset_for(epoch);
    }
    if let Ok(mut control) = control.lock() {
        control.close_all();
    }
    // The open takes seconds; keep the backend lock free so the listener
    // keeps answering with "no device" while the unit is prepared.
    let opened = match open_core_unit(
        effective_kind,
        Some(effective_model),
        serial,
        None,
        extra,
        None,
        mismatch,
        settings,
        false,
        true,
        false,
        is_mock_switch,
    ) {
        Ok(opened) => opened,
        Err(error) => {
            // A failed switch keeps the old unit when it is still present.
            let old_present = was_present
                && presence
                    .lock()
                    .ok()
                    .and_then(|presence| presence.clone())
                    .is_some_and(|unit| unit_present(&unit));
            if old_present {
                present.store(true, Ordering::SeqCst);
            }
            mismatch.clear();
            return Err(error);
        }
    };
    // Confirm the new handle before it is advertised.  A unit that was
    // unplugged or reset while the state loaded is not the unit TD opened.
    let new_present = opened.backend.device_present()
        && opened
            .presence
            .as_ref()
            .is_none_or(|presence| unit_present(presence));
    if !new_present {
        let old_present = was_present
            && presence
                .lock()
                .ok()
                .and_then(|presence| presence.clone())
                .is_some_and(|unit| unit_present(&unit));
        if old_present {
            present.store(true, Ordering::SeqCst);
        }
        mismatch.clear();
        return Err("the selected unit disappeared before it was ready".into());
    }
    // The served name, the backend and the state file swap together so a
    // state fetch cannot see the new model under the old device name.
    {
        let mut device = served
            .write()
            .map_err(|_| "the device lock is poisoned".to_string())?;
        let mut path = state_path
            .lock()
            .map_err(|_| "the state path lock is poisoned".to_string())?;
        let mut guard = backend
            .lock()
            .map_err(|_| "the device lock is poisoned".to_string())?;
        *guard = opened.backend;
        *path = opened.state_path;
        if let Ok(mut presence) = presence.lock() {
            *presence = opened.presence;
        }
        device.name = opened.served_name;
        device.id = new_device_id();
        info!("switched to {} as id {}", device.name, device.id);
    }
    // The unit now being served becomes the stored selected unit, so the
    // next start serves it again.  A mock switch has no presence and
    // records nothing.
    if let Some(unit) = presence.lock().ok().and_then(|slot| slot.clone()) {
        if let Ok(mut state) = settings.lock() {
            state.set_selected_unit(
                &unit.identity.model_name(),
                Some(unit.identity.serial()),
            );
            if let Err(error) = state.save() {
                warn!("cannot save the selected unit: {error}");
            }
        }
    }
    // The incoming unit's stored ARC assignments configure its executor
    // before the unit is advertised.
    totalcontrol::link::push_arc_assignments(backend, settings);
    // A session that attached while the unit was being prepared
    // carries the epoch from switch entry but was served by the
    // placeholder backend.  Bump again at swap completion so it
    // closes by epoch mismatch and reconnects to the real unit,
    // instead of holding the placeholder snapshot forever.
    let epoch = session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut remote) = remote.lock() {
        remote.reset_for(epoch);
    }
    if let Ok(mut control) = control.lock() {
        control.close_all();
    }
    if let Ok(mut slot) = sync_error.lock() {
        *slot = opened.sync_error;
    }
    served_mock.store(is_mock_switch, Ordering::SeqCst);
    present.store(true, Ordering::SeqCst);
    mismatch.clear();
    Ok(())
}

/// The switch callback the settings socket calls.
fn switch_callback(
    kind: Option<String>,
    extra: Option<PathBuf>,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    served: Arc<RwLock<Device>>,
    state_path: Arc<Mutex<Option<PathBuf>>>,
    session_epoch: Arc<AtomicU64>,
    remote: Arc<Mutex<RemoteSessions>>,
    control: Arc<Mutex<http::ControlRegistry>>,
    presence: Arc<Mutex<Option<UnitPresence>>>,
    present: Arc<AtomicBool>,
    switching: Arc<AtomicBool>,
    mismatch: Arc<MismatchSlot>,
    settings: Arc<Mutex<TcsSettings>>,
    sync_error: Arc<Mutex<Option<String>>>,
    last_error: Arc<Mutex<Option<String>>>,
    served_mock: Arc<AtomicBool>,
) -> totalcontrol::settings::SwitchFn {
    Arc::new(move |model: &str, serial: Option<&str>| {
        let Some(kind) = kind.as_deref() else {
            return Err("this server serves a captured state, not a device".into());
        };
        let result = switch_unit(
            &backend,
            &served,
            &state_path,
            &session_epoch,
            &remote,
            &control,
            &presence,
            &present,
            &switching,
            &mismatch,
            &settings,
            &sync_error,
            kind,
            extra.as_deref(),
            model,
            serial,
            &served_mock,
        );
        if let Ok(mut error) = last_error.lock() {
            *error = result.as_ref().err().cloned();
        }
        result
    })
}

/// The rate the source-rate lock last forced, so shutdown can release it.
static SOURCE_LOCK_APPLIED: AtomicU32 = AtomicU32::new(0);

/// The TCS audio-path service.
///
/// It follows the active playback source while the source-rate lock is on,
/// applies the fallback rate force, and keeps the desired quantum at or above
/// the pitch-safe minimum when the graph rate changes. It never fights a node
/// conductor and never clears a global force another client wrote.
/// Card-id resolution, the virtual-surround bridge, and the audio
/// performance holder for the TCS-owned engine plane.  All three run
/// in TCS so a headless server holds them without any GUI attached.
fn spawn_engine_housekeeping(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    settings: Arc<Mutex<TcsSettings>>,
    engine: Arc<totalcontrol::link::EngineShared>,
) {
    // Card id cell for the audio-path service.
    {
        let backend = Arc::clone(&backend);
        let card = Arc::clone(&engine.card);
        thread::spawn(move || {
            loop {
                if SHUTDOWN.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(id) = totalcontrol::settings::served_card_id(&backend) {
                    let mut cell = card.lock().unwrap();
                    if *cell != id {
                        *cell = id;
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        });
    }
    // Virtual surround bridge: spawn/stop on the 5.1 flag edge.
    {
        let backend = Arc::clone(&backend);
        thread::spawn(move || {
            let mut running = false;
            loop {
                if SHUTDOWN.load(Ordering::SeqCst) {
                    return;
                }
                let want = backend.lock().unwrap().surround_51();
                if want != running {
                    let command = if want { "start51" } else { "stop51" };
                    let target = if want {
                        totalcontrol_core::pw_clock::fireface_sink_name()
                    } else {
                        None
                    };
                    match surround_run(command, target.as_deref()) {
                        Ok(()) => running = want,
                        Err(e) => {
                            log::warn!("surround {command}: {e}");
                            thread::sleep(Duration::from_secs(5));
                        }
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }
    // Audio performance holder: held only while the card streams.
    {
        thread::spawn(move || {
            let mut holder = totalcontrol::audio_perf::Holder::default();
            loop {
                if SHUTDOWN.load(Ordering::SeqCst) {
                    return;
                }
                let (enabled, us) = {
                    let state = settings.lock().unwrap();
                    (
                        state.extra.get("audio_performance").and_then(|v| v.as_bool()).unwrap_or(false),
                        state.extra.get("audio_perf_max_sleep_us").and_then(|v| v.as_i64()).unwrap_or(10) as i32,
                    )
                };
                let snap = engine.snapshot();
                let streaming = snap.stream.is_some() || snap.sink_running;
                let _ = holder.apply(enabled && streaming, us);
                thread::sleep(Duration::from_millis(500));
            }
        });
    }
}

fn surround_script_path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("TOTALCONTROL_SURROUND_SCRIPT") {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1) {
            let candidate = dir.join("scripts/totalcontrol-surround.sh");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in ["totalcontrol-surround", "totalcontrol-surround.sh"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn surround_run(command: &str, target: Option<&str>) -> Result<(), String> {
    let script = surround_script_path().ok_or_else(|| "surround helper not found".to_string())?;
    let mut process = std::process::Command::new("bash");
    process.arg(script).arg(command);
    if let Some(target) = target {
        process.arg(target);
    }
    let status = process.status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("helper exited with {status}"))
    }
}

fn spawn_engine_service(
    settings: Arc<Mutex<TcsSettings>>,
    backend: Arc<Mutex<Box<dyn Backend>>>,
) {
    let _ = thread::Builder::new()
        .name("totalcontrol-engine".into())
        .spawn(move || {
            let mut own_force: Option<u32> = None;
            let mut waiting: Option<(u32, Instant)> = None;
            let mut was_enabled = false;
            let mut last_card_rate: Option<u32> = None;
            let mut last_rate_change_at: Option<Instant> = None;
            let mut was_running = false;
            let mut applied_policy: Option<(u32, u32, Instant)> = None;
            // Source-stream boundary tracking for the fallback force: a
            // force re-prepares the driver under a flowing stream, which
            // renegotiates its format underneath the player. The force is
            // therefore applied only at a stream boundary (a new source
            // serial, or a suspended-to-running edge), never mid-stream.
            let mut last_source_serial: Option<u64> = None;
            let mut source_was_running = false;
            let mut source_boundary_at: Option<Instant> = None;
            // Allowed-rates ownership (see `allowed_rates_to_restore`):
            // the list TCS wrote, and the list it replaced.
            let mut allowed_saved: Option<Vec<u32>> = None;
            let mut allowed_written: Option<Vec<u32>> = None;
            let mut allowed_checked_at: Option<Instant> = None;
            let mut last_run_seq: Option<u32> = None;
            let mut reapply_due: Option<Instant> = None;
            loop {
                if SHUTDOWN.load(Ordering::SeqCst) {
                    release_own_force(own_force);
                    if let Some(restore) = totalcontrol::settings::allowed_rates_to_restore(
                        pw_clock::read_allowed_rates().as_deref(),
                        allowed_written.as_deref(),
                        allowed_saved.as_deref(),
                    ) {
                        let _ = pw_clock::set_allowed_rates(&restore);
                    }
                    return;
                }
                let clock = pw_clock::read();
                let source = pw_clock::playback_sources()
                    .and_then(|list| pw_clock::select_playback_source(&list));
                {
                    let serial = source.as_ref().map(|source| source.serial);
                    let running = source.as_ref().is_some_and(|source| source.running);
                    if serial != last_source_serial || (running && !source_was_running) {
                        source_boundary_at = Some(Instant::now());
                    }
                    last_source_serial = serial;
                    source_was_running = running;
                }
                let conductors = pw_clock::conductors().unwrap_or_default();
                let (card, run_seq) = served_card_and_run_seq(&backend);
                let card_rate = card
                    .as_deref()
                    .and_then(pw_clock::card_stream)
                    .map(|stream| stream.rate);
                // The served card's PCM owner, from kernel ground truth.
                // The source and conductor lists are graph-global. Only
                // the owner says whether this card's graph may be made to
                // follow a source: jackd or a direct-ALSA DAW holding the
                // card ends the lock's authority over the rate force.
                let card_owner = card
                    .as_deref()
                    .and_then(pw_clock::card_pcm_status)
                    .and_then(|status| status.owner_pid)
                    .and_then(pw_clock::process_comm);
                let card_owner = audio_path::PcmOwner::from_comm(card_owner.as_deref());
                let card_external = matches!(
                    card_owner,
                    audio_path::PcmOwner::Jack
                        | audio_path::PcmOwner::DirectAlsa
                        | audio_path::PcmOwner::Unknown
                );
                // Keep the graph's allowed rates equal to the served
                // device's envelope. A default or a source request outside
                // the list snaps to the list instead of the device rate.
                // The check is throttled: reading the list is a metadata
                // round-trip the 250 ms loop does not need every pass.
                let allowed_due = allowed_checked_at
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(5));
                if allowed_due {
                    allowed_checked_at = Some(Instant::now());
                    if let Some(card_id) = card.as_deref() {
                        let mut wanted = audio_path::RateCaps::for_card(card_id)
                            .map(|caps| caps.rates().to_vec())
                            .filter(|rates| !rates.is_empty())
                            .unwrap_or_else(|| pw_clock::DEVICE_SAMPLE_RATES.to_vec());
                        wanted.sort_unstable();
                        wanted.dedup();
                        if let Some(current) = pw_clock::read_allowed_rates() {
                            // Another writer replaced the list TCS wrote:
                            // drop the claim instead of fighting over it.
                            if allowed_written.as_ref() == Some(&current) {
                                // Still ours.
                            } else if allowed_written.is_some() {
                                allowed_written = None;
                                allowed_saved = None;
                            }
                            if current == wanted {
                                allowed_written = Some(wanted);
                            } else if let Some(write) = totalcontrol::settings::allowed_rates_to_write(
                                &current,
                                allowed_written.as_deref(),
                                &wanted,
                            ) {
                                if allowed_written.is_none() {
                                    allowed_saved = Some(current);
                                }
                                match pw_clock::set_allowed_rates(&write) {
                                    Ok(()) => allowed_written = Some(write),
                                    Err(error) => warn!(
                                        "engine service: cannot set allowed rates: {error}"
                                    ),
                                }
                            }
                        }
                    }
                }
                let enabled = settings
                    .lock()
                    .map(|settings| settings.source_rate_lock())
                    .unwrap_or(false);
                // Another client's global force is a rate conductor. TCS
                // releases only its own force and never overwrites this one.
                let other_global_force = clock.as_ref().is_some_and(|clock| {
                    clock.force_rate > 0 && own_force != Some(clock.force_rate)
                });
                let node_rate_conducted = conductors
                    .iter()
                    .any(|conductor| conductor.forces_rate() || conductor.lock_rate);
                let rate_conducted = node_rate_conducted || other_global_force;

                if enabled != was_enabled {
                    if !enabled {
                        release_own_force(own_force);
                        own_force = None;
                    }
                    waiting = None;
                    was_enabled = enabled;
                }

                // Rate changes are adopted, never bumped (Option 1): the
                // running rate and a pitch-safe stored quantum become the
                // defaults for the next start. The running graph is not
                // re-prepared mid-playback; PipeWire's lightweight rate
                // switch handles it, as the legacy GUI relied on.
                let running_now = card_rate.is_some();
                let rate_changed =
                    matches!((last_card_rate, card_rate), (Some(prev), Some(now)) if prev != now);
                if rate_changed {
                    last_rate_change_at = Some(Instant::now());
                    if let Some(rate) = card_rate {
                        if let Ok(mut guard) = settings.lock() {
                            let _ = adopt_running_rate(&backend, &mut guard, rate);
                        }
                    }
                }
                if card_rate.is_some() {
                    last_card_rate = card_rate;
                }
                // Engine-run epoch: a bump means the unit reloaded its
                // stored mixer (prepare, recovery, resume — including
                // same-rate restarts invisible to the rate watch above).
                // Reapply the model scene after a debounce, re-arming on
                // every bump so recovery churn settles first.  The first
                // observation only baselines the epoch.
                if let Some(seq) = run_seq {
                    if last_run_seq.is_some_and(|prev| prev != seq) {
                        reapply_due = Some(Instant::now() + Duration::from_secs(1));
                    }
                    last_run_seq = Some(seq);
                }
                if reapply_due.is_some_and(|due| Instant::now() >= due) {
                    reapply_due = None;
                    if let Ok(mut guard) = backend.lock() {
                        let live = guard.persist_live_state();
                        if let Err(error) = guard.load_live_state(&live) {
                            warn!("engine-run scene reapply failed: {error}");
                        } else {
                            info!("reapplied the mixer scene after an engine run");
                        }
                    }
                }
                // Owner release: write the stored defaults so the next start
                // opens at them. The quantum default is sanitized to the
                // pitch-safe minimum at the desired rate: a stored value
                // below it (an old discretionary choice) must not become the
                // graph default the next start inherits.
                if was_running && !running_now {
                    if let Ok(mut guard) = settings.lock() {
                        if let Some(rate) = guard.desired_rate() {
                            let _ = pw_clock::set_default_rate(rate);
                        }
                        let sanitized = totalcontrol::settings::served_card_id(&backend)
                            .as_deref()
                            .and_then(audio_path::RateCaps::for_card)
                            .and_then(|caps| {
                                let rate = guard.desired_rate().unwrap_or(0);
                                let period = totalcontrol::settings::policy_period(
                                    &caps,
                                    rate,
                                    None,
                                    guard.desired_quantum(),
                                );
                                (period > 0).then_some(period)
                            });
                        if let Some(period) = sanitized {
                            if guard.desired_quantum().is_some_and(|q| q < period) {
                                guard.set_desired_quantum(Some(period));
                                if let Err(error) = guard.save() {
                                    warn!("tcs settings write failed: {error}");
                                }
                            }
                            let _ = pw_clock::set_default_quantum(period);
                        } else if let Some(quantum) = guard.desired_quantum() {
                            let _ = pw_clock::set_default_quantum(quantum);
                        }
                    }
                }
                was_running = running_now;
                let _ = last_rate_change_at;
                let quantum_rate = card_rate
                    .or_else(|| source.as_ref().map(|source| source.rate))
                    .or_else(|| clock.as_ref().map(|clock| clock.effective_rate()))
                    .unwrap_or(0);

                // The scheduling policy is the host's, not the graph's. Pin
                // the period on the served unit's nodes, size the cushion
                // from it and keep both nodes on interrupt scheduling.
                // While a PCM runs the pin is the running period (the SPA
                // node's sticky period): re-asserting it changes nothing at
                // the next re-prepare. While idle the pin is the stored
                // desired quantum raised to the pitch-safe minimum, so the
                // next start opens at a safe period instead of collapsing
                // to an old stored value between tracks. Re-assert on a
                // rate, quantum or node change, and periodically: the props
                // land at the bounded transfer or the next re-prepare, and
                // a failed write is retried rather than marked applied.
                let running_period = card
                    .as_deref()
                    .and_then(pw_clock::card_stream)
                    .map(|stream| stream.period)
                    .filter(|period| *period > 0);
                let policy_period = settings
                    .lock()
                    .ok()
                    .and_then(|settings| {
                        let desired = settings.desired_quantum();
                        let caps = card
                            .as_deref()
                            .and_then(audio_path::RateCaps::for_card);
                        let period = match caps {
                            Some(caps) => totalcontrol::settings::policy_period(
                                &caps,
                                quantum_rate,
                                running_period,
                                desired,
                            ),
                            None => running_period.unwrap_or(0),
                        };
                        (period > 0).then_some(period)
                    })
                    .unwrap_or(0);
                let policy_stale = applied_policy.is_none_or(|(rate, period, at)| {
                    rate != quantum_rate
                        || period != policy_period
                        || at.elapsed() >= Duration::from_secs(5)
                });
                if policy_stale && policy_period > 0 && quantum_rate > 0 {
                    if let Some(card_id) = card.as_deref() {
                        if apply_engine_policy(card_id, policy_period) {
                            applied_policy =
                                Some((quantum_rate, policy_period, Instant::now()));
                        }
                    }
                }

                let desired = audio_path::source_lock_rate(enabled, source.as_ref(), &conductors)
                    .filter(|rate| !rate_conducted && !card_external);
                let Some(rate) = desired else {
                    release_own_force(own_force);
                    own_force = None;
                    waiting = None;
                    thread::sleep(Duration::from_millis(250));
                    continue;
                };

                // The source rate is the graph default. A source that is the
                // only active stream may make PipeWire renegotiate the device
                // on its own; a source that is resampled behind another
                // running stream needs the fallback force. The force is
                // applied only at a stream boundary (see the boundary
                // tracking above): a mid-stream force renegotiates the
                // format under the flowing stream and can leave it sounding
                // wrong until restarted. A source that changes rate
                // mid-stream without restarting stays resampled until its
                // next boundary.
                if clock.as_ref().map(|clock| clock.rate) != Some(rate) {
                    if let Err(error) = pw_clock::set_default_rate(rate) {
                        warn!(
                            "source-rate lock: cannot set the graph default {rate} Hz: {error}"
                        );
                    }
                }
                if own_force.is_some_and(|applied| applied != rate) {
                    // A new source rate: release the old force so the player's
                    // re-link can request its own file rate before we decide.
                    release_own_force(own_force);
                    own_force = None;
                    waiting = Some((rate, Instant::now()));
                }
                if own_force == Some(rate) {
                    // TCS is holding the source at its rate.
                    waiting = None;
                } else if source_boundary_at
                    .is_some_and(|at| at.elapsed() <= Duration::from_secs(2))
                    && audio_path::source_force_needed(rate, card_rate, own_force)
                {
                    match waiting {
                        Some((pending, since)) if pending == rate => {
                            if since.elapsed() >= Duration::from_millis(300) {
                                if let Err(error) = pw_clock::force_rate(rate) {
                                    warn!("source-rate lock: cannot force {rate} Hz: {error}");
                                } else {
                                    own_force = Some(rate);
                                    SOURCE_LOCK_APPLIED.store(rate, Ordering::SeqCst);
                                    waiting = None;
                                    confirm_source_force(card.as_deref(), rate);
                                }
                            }
                        }
                        _ => waiting = Some((rate, Instant::now())),
                    }
                } else {
                    waiting = None;
                }
                thread::sleep(Duration::from_millis(250));
            }
        });
}

/// Apply the one host scheduling policy to the served unit's Pro Audio
/// nodes. The period is the desired graph quantum; the cushion is two
/// periods. Returns false when a write fails, so the caller retries instead
/// of marking the policy applied. The props reach a running PCM at its next
/// re-prepare.
fn apply_engine_policy(card_id: &str, period: u32) -> bool {
    if period == 0 {
        return false;
    }
    let Some((output, input)) = pw_clock::fireface_pro_node_ids_for_card(card_id) else {
        warn!("engine policy: no Pro Audio nodes for card {card_id}");
        return false;
    };
    let policy = pw_clock::SchedPolicy {
        disable_tsched: true,
        headroom: period.saturating_mul(2),
        start_delay: 0,
        period_num: 32,
        period_size: period,
    };
    let mut ok = true;
    for node in [output, input] {
        if let Err(error) = pw_clock::set_sched_policy(node, &policy) {
            warn!("engine policy: node {node}: {error}");
            ok = false;
        }
    }
    ok
}

/// Confirm that the running PCM reached the forced rate. The metadata write is
/// the action; `hw_params` is the postcondition.
fn confirm_source_force(card_id: Option<&str>, rate: u32) {
    let Some(card_id) = card_id else { return };
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if pw_clock::card_stream(card_id).map(|stream| stream.rate) == Some(rate) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    warn!("source-rate lock: the card did not confirm {rate} Hz");
}

/// Release the global rate force only when TCS applied it and it is still
/// TCS's value. Never clear another client's force.
fn release_own_force(own_force: Option<u32>) {
    let Some(rate) = own_force else { return };
    let applied = SOURCE_LOCK_APPLIED.swap(0, Ordering::SeqCst);
    if applied != rate {
        return;
    }
    if pw_clock::read().map(|clock| clock.force_rate) != Some(rate) {
        return;
    }
    if let Err(error) = pw_clock::force_rate(0) {
        warn!("source-rate lock: release failed: {error}");
    }
}

/// Release the force at process shutdown only when it is still TCS's value.
fn release_static_force() {
    let rate = SOURCE_LOCK_APPLIED.swap(0, Ordering::SeqCst);
    if rate == 0 {
        return;
    }
    if pw_clock::read().map(|clock| clock.force_rate) != Some(rate) {
        return;
    }
    if let Err(error) = pw_clock::force_rate(0) {
        log::warn!("source-rate lock release at shutdown failed: {error}");
    }
}

/// Drain the driver event FIFO even when no Remote client is connected.
///
/// The driver holds meter, state and status events in a 64 KiB FIFO. Without a
/// reader it drops them (`events_dropped`) and the front panel stops updating.
/// `poll_changes` calls the device's `poll_events`, reconciles the served
/// model from device state, and diffs the served blob. Recording its changed
/// records into the shared remote log is what delivers device-originated
/// changes (front panel, ARC standalone execution, another controller) to
/// every serving transport. Client writes enter the log through `apply`
/// directly and are absorbed into the poll baseline, so they are not echoed.
fn spawn_event_drain(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
) {
    let _ = thread::Builder::new()
        .name("totalcontrol-event-drain".into())
        .spawn(move || loop {
            if SHUTDOWN.load(Ordering::SeqCst) {
                return;
            }
            // Lock order is backend before remote, held only for this
            // atomic poll-and-record step.  No path may lock backend
            // while holding remote; every other backend/remote pair
            // drops the first guard before taking the second.
            if let Ok(mut backend) = backend.try_lock() {
                if let Ok(mut remote) = remote.lock() {
                    poll_device_changes(&mut **backend, &mut remote);
                }
            }
            thread::sleep(Duration::from_millis(100));
        });
}

/// One drain step: poll device-originated changes and record them into the
/// shared remote log, then drain meters.
fn poll_device_changes(backend: &mut dyn Backend, remote: &mut RemoteSessions) {
    let changed = backend.poll_changes();
    let _ = backend.meters();
    if !changed.is_empty() {
        remote.record(&changed, None);
    }
}

fn spawn_state_saver(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    served: Arc<RwLock<Device>>,
    path: Arc<Mutex<Option<PathBuf>>>,
    save_now: Arc<AtomicBool>,
    udp_stop: Arc<AtomicBool>,
    udp_done: Arc<AtomicBool>,
    control: Arc<Mutex<http::ControlRegistry>>,
    present: Arc<AtomicBool>,
    switching: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let interval = std::env::var("TOTALCONTROL_STATE_SAVE_SECS")
            .ok()
            .and_then(|value| value.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(60));
        let mut last: Vec<u8> = Vec::new();
        let mut last_generation: Option<u64> = None;
        let mut last_path: Option<PathBuf> = None;
        let mut last_save = Instant::now();
        loop {
            if SHUTDOWN.load(Ordering::SeqCst) {
                // Close every live session with 0x11 on both channels before
                // the process exits.  The UDP loop closes its sessions on
                // the next read timeout; the TCP control connections are
                // closed here, synchronously.  Then save a held unit and exit.
                udp_stop.store(true, Ordering::SeqCst);
                if let Ok(mut control) = control.lock() {
                    control.close_all();
                }
                // Wait for the UDP loop to send every 0x11, rather than
                // exiting on a fixed sleep that can cut the close off.
                let deadline = Instant::now() + Duration::from_secs(2);
                while !udp_done.load(Ordering::SeqCst) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                // Let an in-flight ownership transition finish its own save
                // before the shutdown save reads the backend.
                let deadline = Instant::now() + Duration::from_secs(2);
                while switching.load(Ordering::SeqCst) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                let current = path.lock().ok().and_then(|path| path.clone());
                let _served = served.read().ok();
                if present.load(Ordering::SeqCst) {
                    if let Some(current) = current {
                        if let Ok(backend) = backend.lock() {
                            let blob =
                                live_state::encode_snapshot(backend.live_state_snapshot());
                            // The shutdown save is unconditional: a
                            // quit inside the periodic window must
                            // not lose the newest edits to a stale
                            // "already saved" comparison.
                            match write_state_atomic(&current, &blob) {
                                Ok(()) => info!("state: wrote {} on shutdown", current.display()),
                                Err(error) => {
                                    log::warn!("shutdown state save failed: {error}")
                                }
                            }
                        }
                    }
                }
                // Release the graph rate force TCS applied, so the next host
                // engine start is not pinned to the last source.
                release_static_force();
                std::process::exit(0);
            }
            // The served unit can change under the saver; the current path
            // follows the current unit.
            let current = path.lock().ok().and_then(|path| path.clone());
            let Some(current) = current else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };
            if !present.load(Ordering::SeqCst) {
                // A waiting TD has no held unit.  It never writes a
                // placeholder document over a unit's TCS-state.
                save_now.store(false, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(500));
                continue;
            }
            let forced = save_now.swap(false, Ordering::Relaxed);
            // A unit switch starts a new backend and a new file.  Snapshot it
            // even when its generation happens to match the outgoing unit.
            if last_path.as_ref() != Some(&current) {
                last_generation = None;
                last_path = Some(current.clone());
            }
            // Hold the served identity across the snapshot and the write.
            // The release and switch transitions take the write lock, so a
            // final state save cannot be overtaken by an older snapshot.
            {
                let _served = match served.read() {
                    Ok(served) => served,
                    Err(_) => return,
                };
                if !present.load(Ordering::SeqCst) {
                    save_now.store(false, Ordering::Relaxed);
                } else {
                    // Take the snapshot under the lock.  The generation and
                    // the present flag are read in the same critical section,
                    // so a release cannot be missed between the check and the
                    // snapshot.
                    let snapshot = match backend.lock() {
                        Ok(backend) => {
                            if !present.load(Ordering::SeqCst) {
                                None
                            } else {
                                let generation = backend.live_state_generation();
                                let dirty = generation.map_or(true, |generation| {
                                    Some(generation) != last_generation
                                });
                                if dirty && (forced || last_save.elapsed() >= interval) {
                                    Some((generation, backend.live_state_snapshot()))
                                } else {
                                    None
                                }
                            }
                        }
                        Err(_) => return,
                    };
                    if let Some((generation, snapshot)) = snapshot {
                        let blob = live_state::encode_snapshot(snapshot);
                        if blob == last {
                            // The generation moved but the document did not.
                            last_generation = generation;
                            last_save = Instant::now();
                        } else {
                            match write_state_atomic(&current, &blob) {
                                Ok(()) => {
                                    last = blob;
                                    last_generation = generation;
                                    last_save = Instant::now();
                                }
                                Err(error) => log::warn!("state save failed: {error}"),
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

/// A candidate TD may open while it waits for a unit.
#[derive(Clone, Debug)]
struct Candidate {
    identity: ServedIdentity,
}

impl Candidate {
    fn serial(&self) -> &str {
        self.identity.serial()
    }
}

fn model_arg(identity: &ServedIdentity) -> &'static str {
    identity.switch_model()
}

/// Whether `candidate` is the unit `want` names: same served class,
/// and the serial matches when `want` carries one.
fn candidate_matches(want: &ServedIdentity, candidate: &ServedIdentity) -> bool {
    want.switch_model() == candidate.switch_model()
        && (want.serial().is_empty() || want.serial() == candidate.serial())
}

/// Replace the port of a `host:port` listener address.
fn with_listener_port(address: &str, port: u16) -> String {
    match address.rsplit_once(':') {
        Some((host, _)) => format!("{host}:{port}"),
        None => format!("0.0.0.0:{port}"),
    }
}

/// The unit named on the command line, when it names a concrete model.
///
/// An unknown `--model` value is an error, never a silent fallthrough
/// to stored or tray selection (generic-audit §C.2). `auto` and an
/// absent value both mean no concrete request.
fn requested_identity(config: &Config) -> Result<Option<ServedIdentity>, String> {
    let serial = config.serial.clone().unwrap_or_default();
    let identity = match config.model.as_deref() {
        None | Some("auto") => return Ok(None),
        Some("uc") => ServedIdentity::Fireface(
            totalcontrol_core::fireface::device::DeviceIdentity {
                model: totalcontrol_core::fireface::device::Model::Uc,
                serial,
            },
        ),
        Some("ucx") => ServedIdentity::Fireface(
            totalcontrol_core::fireface::device::DeviceIdentity {
                model: totalcontrol_core::fireface::device::Model::Ucx,
                serial,
            },
        ),
        Some("babyface_classic" | "babyface-classic") => {
            ServedIdentity::BabyfaceClassic { serial }
        }
        Some("babyface_pro" | "babyface-pro") => ServedIdentity::BabyfacePro { serial },
        Some("packed") => ServedIdentity::Packed {
            serial,
            profile: totalcontrol_core::profile::ProfileId::UcxIi,
        },
        Some(other) => {
            return Err(format!(
                "unknown --model {other:?}: expected ucx, uc, babyface_classic, babyface_pro, packed or auto"
            ));
        }
    };
    Ok(Some(identity))
}

/// Select one unit from the present units.
///
/// Priority: the last served identity in this process, then the unit
/// named on the command line, then the unit stored in TCS settings, then
/// the tray's last-requested hint, then the only present unit.  A host
/// with several unselected units waits for a user choice.
fn choose_candidate(
    last_identity: Option<&ServedIdentity>,
    requested: Option<&ServedIdentity>,
    stored: Option<&totalcontrol::tcs_settings::SelectedUnit>,
) -> Option<Candidate> {
    let mut found: Vec<Candidate> = totalcontrol_core::fireface::device::Fireface::enumerate()
        .into_iter()
        .map(|info| Candidate {
            identity: ServedIdentity::Fireface(
                totalcontrol_core::fireface::device::DeviceIdentity {
                    model: info.model,
                    serial: info.serial,
                },
            ),
        })
        .collect();
    #[cfg(feature = "alsa")]
    found.extend(
        totalcontrol_core::BabyfaceClassic::discover()
            .into_iter()
            .map(|(_card, serial)| Candidate {
                identity: ServedIdentity::BabyfaceClassic { serial },
            }),
    );
    #[cfg(feature = "alsa")]
    found.extend(
        totalcontrol_core::BabyfaceClassic::discover_pro()
            .into_iter()
            .map(|(_card, serial)| Candidate {
                identity: ServedIdentity::BabyfacePro { serial },
            }),
    );
    #[cfg(feature = "alsa")]
    found.extend(
        totalcontrol_core::fireface::Packed::discover()
            .into_iter()
            .map(|(_card, profile, serial)| Candidate {
                identity: ServedIdentity::Packed { serial, profile },
            }),
    );
    if let Some(last) = last_identity {
        if let Some(candidate) = found
            .iter()
            .find(|candidate| candidate_matches(last, &candidate.identity))
        {
            return Some(candidate.clone());
        }
    }
    if let Some(requested) = requested {
        if let Some(candidate) = found
            .iter()
            .find(|candidate| candidate_matches(requested, &candidate.identity))
        {
            return Some(candidate.clone());
        }
    }
    if let Some(stored) = stored {
        if let Some(candidate) = found.iter().find(|candidate| {
            candidate.identity.model_name() == stored.model
                && stored
                    .serial
                    .as_deref()
                    .is_none_or(|serial| serial.is_empty() || serial == candidate.serial())
        }) {
            return Some(candidate.clone());
        }
    }
    let selection = totalcontrol_core::tray_config::load();
    if let Some(model) = selection.model.as_deref() {
        if let Some(candidate) = found.iter().find(|candidate| {
            candidate.identity.model_name() == model
                && selection
                    .serial
                    .as_deref()
                    .is_none_or(|serial| serial.is_empty() || serial == candidate.serial())
        }) {
            return Some(candidate.clone());
        }
    }
    if found.len() == 1 {
        return found.into_iter().next();
    }
    None
}

/// Run the release transition for the held unit.
///
/// TCS stops advertising, closes the sessions, saves the unit's TCS-state,
/// drops the device handle and enters `Waiting`. The process stays alive.
#[allow(clippy::too_many_arguments)]
fn release_unit(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    served: &Arc<RwLock<Device>>,
    state_path: &Arc<Mutex<Option<PathBuf>>>,
    session_epoch: &AtomicU64,
    remote: &Arc<Mutex<RemoteSessions>>,
    control: &Arc<Mutex<http::ControlRegistry>>,
    presence: &Arc<Mutex<Option<UnitPresence>>>,
    present: &Arc<AtomicBool>,
    switching: &Arc<AtomicBool>,
) -> Result<(), String> {
    let _transition = begin_transition(switching)?;
    let _device = served
        .write()
        .map_err(|_| "the device lock is poisoned".to_string())?;
    present.store(false, Ordering::SeqCst);
    let path = state_path.lock().ok().and_then(|path| path.clone());
    let save_result = match backend.lock() {
        Ok(mut backend) => {
            let blob = live_state::encode_snapshot(backend.live_state_snapshot());
            let result = match &path {
                Some(path) => write_state_atomic(path, &blob)
                    .map_err(|error| format!("cannot save the state: {error}")),
                None => Ok(()),
            };
            *backend = Box::new(BlobBackend::empty());
            result
        }
        Err(_) => Err("the device lock is poisoned".to_string()),
    };
    if let Ok(mut presence) = presence.lock() {
        *presence = None;
    }
    let epoch = session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut remote) = remote.lock() {
        remote.reset_for(epoch);
    }
    if let Ok(mut control) = control.lock() {
        control.close_all();
    }
    save_result
}

/// Watch the held unit and adopt a supported unit while TD waits.
#[allow(clippy::too_many_arguments)]
fn spawn_supervisor(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    served: Arc<RwLock<Device>>,
    state_path: Arc<Mutex<Option<PathBuf>>>,
    session_epoch: Arc<AtomicU64>,
    remote: Arc<Mutex<RemoteSessions>>,
    control: Arc<Mutex<http::ControlRegistry>>,
    presence: Arc<Mutex<Option<UnitPresence>>>,
    present: Arc<AtomicBool>,
    switching: Arc<AtomicBool>,
    sync_error: Arc<Mutex<Option<String>>>,
    last_error: Arc<Mutex<Option<String>>>,
    requested: Option<ServedIdentity>,
    switch: totalcontrol::settings::SwitchFn,
    served_mock: Arc<AtomicBool>,
    units: Arc<totalcontrol::link::UnitsSlot>,
    settings: Arc<Mutex<TcsSettings>>,
) {
    thread::spawn(move || {
        let mut last_identity = presence
            .lock()
            .ok()
            .and_then(|presence| presence.as_ref().map(|unit| unit.identity.clone()));
        let mut misses = 0u8;
        let mut retry_at = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(250));
            if SHUTDOWN.load(Ordering::SeqCst) {
                return;
            }
            if switching.load(Ordering::SeqCst) {
                continue;
            }
            // Publish the present list for link clients. The mock
            // entry is always listed; the served identity marks the
            // unit every session is bound to.
            {
                let held_now = presence.lock().ok().and_then(|p| p.clone());
                let served = if served_mock.load(Ordering::SeqCst) {
                    Some(totalcontrol::link::mock_identity())
                } else {
                    held_now.as_ref().map(|unit| {
                        totalcontrol_link::payload::DeviceIdentity {
                            model: unit.identity.model_name(),
                            serial: unit.identity.serial().to_string(),
                            mock: false,
                            incompatible: false,
                            profile_id: Some(unit.identity.profile_label().to_string()),
                            firmware: None,
                            hardware_revision: None,
                        }
                    })
                };
                let mut present_list: Vec<totalcontrol_link::payload::DeviceIdentity> =
                    totalcontrol_core::fireface::device::Fireface::enumerate_all()
                        .into_iter()
                        .map(|info| totalcontrol_link::payload::DeviceIdentity {
                            model: info.model.name().to_string(),
                            serial: info.serial.clone(),
                            mock: false,
                            incompatible: !info.abi_compatible(),
                            profile_id: Some(info.model.profile_id().label().to_string()),
                            firmware: None,
                            hardware_revision: None,
                        })
                        .collect();
                #[cfg(feature = "alsa")]
                present_list.extend(totalcontrol_core::fireface::Packed::discover().into_iter().map(
                    |(_card, profile, serial)| totalcontrol_link::payload::DeviceIdentity {
                        model: ServedIdentity::Packed {
                            serial: serial.clone(),
                            profile,
                        }
                        .model_name(),
                        serial,
                        mock: false,
                        incompatible: false,
                        profile_id: Some(profile.label().to_string()),
                        firmware: None,
                        hardware_revision: None,
                    },
                ));
                #[cfg(feature = "alsa")]
                present_list.extend(
                    totalcontrol_core::BabyfaceClassic::discover_pro()
                        .into_iter()
                        .map(|(_card, serial)| {
                            totalcontrol_link::payload::DeviceIdentity {
                                model: ServedIdentity::BabyfacePro {
                                    serial: serial.clone(),
                                }
                                .model_name(),
                                serial,
                                mock: false,
                                incompatible: false,
                                profile_id: Some(
                                    totalcontrol_core::profile::ProfileId::BabyfacePro
                                        .label()
                                        .to_string(),
                                ),
                                firmware: None,
                                hardware_revision: None,
                            }
                        }),
                );
                #[cfg(feature = "alsa")]
                present_list.extend(
                    totalcontrol_core::BabyfaceClassic::discover()
                        .into_iter()
                        .map(|(_card, serial)| {
                            totalcontrol_link::payload::DeviceIdentity {
                                model: ServedIdentity::BabyfaceClassic {
                                    serial: serial.clone(),
                                }
                                .model_name(),
                                serial,
                                mock: false,
                                incompatible: false,
                                profile_id: Some(
                                    totalcontrol_core::profile::ProfileId::BabyfaceClassic
                                        .label()
                                        .to_string(),
                                ),
                                firmware: None,
                                hardware_revision: None,
                            }
                        }),
                );
                present_list.push(totalcontrol::link::mock_identity());
                units.set(totalcontrol::link::UnitsData {
                    present: present_list,
                    served,
                });
            }
            // A held mock unit stays served until an explicit switch.
            // The supervisor never adopts hardware over it.
            if served_mock.load(Ordering::SeqCst) {
                present.store(true, Ordering::SeqCst);
                misses = 0;
                continue;
            }
            let held = presence.lock().ok().and_then(|presence| presence.clone());
            if let Some(unit) = held {
                let handle_present = match backend.try_lock() {
                    Ok(backend) => backend.device_present(),
                    Err(std::sync::TryLockError::WouldBlock) => true,
                    Err(std::sync::TryLockError::Poisoned(_)) => false,
                };
                if unit_present(&unit) && handle_present {
                    present.store(true, Ordering::SeqCst);
                    misses = 0;
                    last_identity = Some(unit.identity);
                    continue;
                }
                present.store(false, Ordering::SeqCst);
                misses = misses.saturating_add(1);
                if misses < 2 {
                    continue;
                }
                warn!(
                    "served {} {} is no longer present; waiting",
                    unit.identity.model_name(),
                    unit.identity.serial()
                );
                last_identity = Some(unit.identity);
                let released = release_unit(
                    &backend,
                    &served,
                    &state_path,
                    &session_epoch,
                    &remote,
                    &control,
                    &presence,
                    &present,
                    &switching,
                );
                if let Ok(mut error) = last_error.lock() {
                    *error = released.err();
                }
                if let Ok(mut slot) = sync_error.lock() {
                    *slot = None;
                }
                misses = 0;
                retry_at = Instant::now();
                continue;
            }
            present.store(false, Ordering::SeqCst);
            if Instant::now() < retry_at {
                continue;
            }
            let stored = settings
                .lock()
                .ok()
                .and_then(|state| state.selected_unit().cloned());
            let Some(candidate) =
                choose_candidate(last_identity.as_ref(), requested.as_ref(), stored.as_ref())
            else {
                retry_at = Instant::now() + Duration::from_secs(1);
                continue;
            };
            let model = model_arg(&candidate.identity);
            match switch(model, Some(candidate.serial())) {
                Ok(()) => {
                    misses = 0;
                    last_identity = Some(candidate.identity.clone());
                    if let Ok(mut error) = last_error.lock() {
                        *error = None;
                    }
                }
                Err(switch_error) => {
                    warn!(
                        "cannot serve {} {}: {switch_error}",
                        candidate.identity.model_name(),
                        candidate.serial()
                    );
                    if let Ok(mut slot) = last_error.lock() {
                        *slot = Some(switch_error);
                    }
                    retry_at = Instant::now() + Duration::from_secs(5);
                }
            }
        }
    });
}

/// Random per-process epoch base. A restart never reuses an
/// epoch value, so stale client cursors and queued writes
/// cannot match by coincidence.
fn boot_epoch_base() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    ((std::process::id() as u64) << 32) ^ nanos | 1
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut config = match Config::parse(env::args().skip(1)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    if let Some(host) = &config.connect {
        if let Err(error) = run_client(&config, host) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    if !tray_disabled(&config) {
        if let Err(error) = require_tray() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        spawn_tray_watchdog(tray_socket_path());
    }

    let is_fireface = config.core.as_deref() == Some("fireface");
    let requested = match requested_identity(&config) {
        Ok(requested) => requested,
        Err(error) if is_fireface => {
            eprintln!("{error}");
            std::process::exit(2);
        }
        // Non-fireface cores validate `--model` at their own open.
        Err(_) => None,
    };
    let mismatch = Arc::new(MismatchSlot::new());
    let tcs_settings = Arc::new(Mutex::new(TcsSettings::load()));
    // The stored Remote port binds both listeners unless the command
    // line named an explicit address.
    if let Ok(settings) = tcs_settings.lock() {
        if let Some(port) = settings.remote_port() {
            if !config.http_explicit {
                config.http = with_listener_port(&config.http, port);
            }
            if !config.udp_explicit {
                config.udp = with_listener_port(&config.udp, port);
            }
        }
    }
    if let Ok(settings) = tcs_settings.lock() {
        if let Some(quantum) = settings.desired_quantum() {
            let _ = pw_clock::set_default_quantum(quantum);
        }
        if let Some(rate) = settings.desired_rate() {
            let _ = pw_clock::set_default_rate(rate);
        }
    }
    // The source-rate lock follows the active playback source. It runs for a
    // served device; a captured-state server never touches the host graph.
    let sync_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    // The latest same-host GUI launch or crash problem, reported to
    // the tray popup beside the sync error.
    let gui_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let initial_error: Option<String> = None;
    let opened = if is_fireface {
        // The supervisor opens the first candidate after the settings and
        // HTTP/UDP listeners are running, so the pre-connect capture and a
        // pending question never leave the settings socket unanswered.
        Opened {
            backend: Box::new(BlobBackend::empty()),
            served_name: String::new(),
            state_path: None,
            presence: None,
            sync_error: None,
        }
    } else if let Some(kind) = &config.core {
        match open_core_unit(
            kind,
            config.model.as_deref(),
            config.serial.as_deref(),
            config.device.as_deref(),
            config.extra.as_deref(),
            config.state.as_deref(),
            &mismatch,
            &tcs_settings,
            config.reset_balance_pan,
            config.link_rev,
            config.link_rev_main,
            false,
        ) {
            Ok(opened) => opened,
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    } else {
        match &config.state {
            Some(path) => match BlobBackend::load(path) {
                Ok(backend) => {
                    info!("state: {} records from {}", backend.len(), path.display());
                    Opened {
                        backend: Box::new(backend),
                        served_name: config
                            .device
                            .clone()
                            .unwrap_or_else(|| "Fireface".into()),
                        state_path: Some(path.clone()),
                        presence: None,
                        sync_error: None,
                    }
                }
                Err(error) => {
                    eprintln!("cannot read {}: {error}", path.display());
                    std::process::exit(1);
                }
            },
            None => {
                info!("state: empty model");
                Opened {
                    backend: Box::new(BlobBackend::empty()),
                    served_name: config.device.clone().unwrap_or_else(|| "Fireface".into()),
                    state_path: None,
                    presence: None,
                    sync_error: None,
                }
            }
        }
    };
    let backend = Arc::new(Mutex::new(opened.backend));
    if config.core.is_some() {
        spawn_engine_service(Arc::clone(&tcs_settings), Arc::clone(&backend));
    }
    let served = Arc::new(RwLock::new(Device {
        name: opened.served_name,
        id: config.id,
    }));
    let state_path = Arc::new(Mutex::new(opened.state_path));
    let save_now = Arc::new(AtomicBool::new(false));
    let udp_stop = Arc::new(AtomicBool::new(false));
    let udp_done = Arc::new(AtomicBool::new(false));
    let session_epoch = Arc::new(AtomicU64::new(boot_epoch_base()));
    let state_fetch_waiting = Arc::new(AtomicUsize::new(0));
    let apply_barrier = Arc::new(remote_session::ApplyBarrier::new());
    let control = Arc::new(Mutex::new(http::ControlRegistry::new()));
    let remote = Arc::new(Mutex::new(RemoteSessions::new()));
    if config.core.is_some() {
        totalcontrol::link::push_arc_assignments(&backend, &tcs_settings);
        spawn_event_drain(Arc::clone(&backend), Arc::clone(&remote));
    }
    let presence = Arc::new(Mutex::new(opened.presence));
    let present = Arc::new(AtomicBool::new(
        !is_fireface
            || presence
                .lock()
                .map(|presence| presence.is_some())
                .unwrap_or(false),
    ));
    let switching = Arc::new(AtomicBool::new(false));
    let served_mock = Arc::new(AtomicBool::new(
        config.core.as_deref() == Some("mock"),
    ));
    let units = Arc::new(totalcontrol::link::UnitsSlot::new());
    let last_error = Arc::new(Mutex::new(initial_error));
    if let Ok(mut slot) = sync_error.lock() {
        *slot = opened.sync_error;
    }
    let _session_ticker = remote_session::spawn_ticker(
        Arc::clone(&remote),
        Arc::new(AtomicBool::new(false)),
    );
    install_signal_handlers();
    if is_fireface
        || state_path
            .lock()
            .map(|path| path.is_some())
            .unwrap_or(false)
    {
        spawn_state_saver(
            Arc::clone(&backend),
            Arc::clone(&served),
            Arc::clone(&state_path),
            Arc::clone(&save_now),
            Arc::clone(&udp_stop),
            Arc::clone(&udp_done),
            Arc::clone(&control),
            Arc::clone(&present),
            Arc::clone(&switching),
        );
    }
    // Bind every listener before the first candidate is opened.  The
    // settings socket is claimed first so a pending question can be
    // answered while the open transition is blocked on it.
    let listener = match TcpListener::bind(&config.http) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cannot bind http {}: {error}", config.http);
            std::process::exit(1);
        }
    };
    let socket = match bind_udp_reuse(&config.udp) {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("cannot bind udp {}: {error}", config.udp);
            std::process::exit(1);
        }
    };
    let switch = switch_callback(
        config.core.clone(),
        config.extra.clone(),
        Arc::clone(&backend),
        Arc::clone(&served),
        Arc::clone(&state_path),
        Arc::clone(&session_epoch),
        Arc::clone(&remote),
        Arc::clone(&control),
        Arc::clone(&presence),
        Arc::clone(&present),
        Arc::clone(&switching),
        Arc::clone(&mismatch),
        Arc::clone(&tcs_settings),
        Arc::clone(&sync_error),
        Arc::clone(&last_error),
        Arc::clone(&served_mock),
    );
    let link_writers: totalcontrol::link::Writers = Arc::new(Mutex::new(Vec::new()));
    totalcontrol::settings::serve(
        Arc::clone(&backend),
        config.http.clone(),
        Arc::clone(&remote),
        switch.clone(),
        Arc::clone(&present),
        Arc::clone(&last_error),
        Arc::clone(&mismatch),
        Arc::clone(&tcs_settings),
        Arc::clone(&sync_error),
        Arc::clone(&gui_error),
        Arc::clone(&link_writers),
        config.core.as_deref() == Some("mock"),
    );
    {
        let link_backend = Arc::clone(&backend);
        let link_remote = Arc::clone(&remote);
        let link_epoch = Arc::clone(&session_epoch);
        let link_settings = Arc::clone(&tcs_settings);
        let link_mismatch = Arc::clone(&mismatch);
        let link_endpoint = config.http.clone();
        let engine_shared = Arc::new(totalcontrol::link::EngineShared::new());
        spawn_engine_housekeeping(
            Arc::clone(&backend),
            Arc::clone(&tcs_settings),
            Arc::clone(&engine_shared),
        );
        totalcontrol::surfaces::spawn(
            Arc::clone(&backend),
            Arc::clone(&remote),
            Arc::clone(&tcs_settings),
            Arc::clone(&link_writers),
            Arc::clone(&engine_shared),
        );
        let simulated = config.core.as_deref() == Some("mock");
        let link_units = Arc::clone(&units);
        let link_served_mock = Arc::clone(&served_mock);
        let link_switch = Arc::clone(&switch);
        std::thread::spawn(move || {
            totalcontrol::link::serve(
                link_backend,
                link_remote,
                link_epoch,
                link_settings,
                link_mismatch,
                link_endpoint,
                engine_shared,
                link_writers,
                simulated,
                link_units,
                link_served_mock,
                link_switch,
            );
        });
    }
    if is_fireface {
        spawn_supervisor(
            Arc::clone(&backend),
            Arc::clone(&served),
            Arc::clone(&state_path),
            Arc::clone(&session_epoch),
            Arc::clone(&remote),
            Arc::clone(&control),
            Arc::clone(&presence),
            Arc::clone(&present),
            Arc::clone(&switching),
            Arc::clone(&sync_error),
            Arc::clone(&last_error),
            requested.clone(),
            Arc::clone(&switch),
            Arc::clone(&served_mock),
            Arc::clone(&units),
            Arc::clone(&tcs_settings),
        );
    }

    if let Ok(device) = served.read() {
        info!(
            "serving {} as id {} on http {} and udp {}",
            device.name, device.id, config.http, config.udp
        );
    }

    // The meter file is read on each heartbeat so a different frame can be
    // tested without restarting the server or the client.
    let meter_path = config.meters.clone();
    // The Remote client binds the host port for replies and may send from a
    // different socket, so every reply goes to the host port unless the
    // command line overrides it.
    // `--reply-port 0` replies to the datagram's source port.  A client build
    // that sends from connected sockets without binding the host port needs
    // this; the default keeps the documented host-port reply.
    let reply_port = match config.reply_port {
        Some(0) => None,
        Some(port) => Some(port),
        None => config
            .udp
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok()),
    };
    info!("udp replies to client port {}", reply_port.unwrap_or(0));
    let udp_backend = Arc::clone(&backend);
    let udp_remote = Arc::clone(&remote);
    let udp_fetch_gate = Arc::clone(&state_fetch_waiting);
    let udp_barrier = Arc::clone(&apply_barrier);
    let udp_stop_thread = Arc::clone(&udp_stop);
    let udp_done_thread = Arc::clone(&udp_done);
    let udp_thread = thread::spawn(move || {
        if let Err(error) = udp::serve(
            socket,
            udp_backend,
            udp_remote,
            meter_path,
            reply_port,
            save_now,
            session_epoch,
            udp_fetch_gate,
            udp_barrier,
            udp_stop_thread,
            udp_done_thread,
        ) {
            eprintln!("udp: {error}");
        }
    });

    // The same-host GUI is this server's child for the server's whole
    // life: launched when a unit is served, relaunched with backoff
    // after a crash, stopped on shutdown. Its window visibility is the
    // tray's persisted show preference, not its lifetime. A manually
    // started GUI (another host, or a second terminal) is a pure
    // client and is never spawned from here.
    let gui_supervisor = if gui_disabled(&config) {
        None
    } else {
        Some(spawn_gui_supervisor(
            Arc::clone(&served),
            Arc::clone(&mismatch),
            config.core.as_deref() == Some("mock"),
            Arc::clone(&gui_error),
        ))
    };

    http::serve(
        listener,
        backend,
        served,
        remote,
        state_fetch_waiting,
        apply_barrier,
        control,
        present,
        Arc::clone(&tcs_settings),
    );
    let _ = udp_thread.join();
    // The GUI supervisor stops the GUI child on the shutdown flag and
    // exits; join it so no GUI outlives this server process.
    SHUTDOWN.store(true, Ordering::SeqCst);
    if let Some(supervisor) = gui_supervisor {
        let _ = supervisor.join();
    }
}

#[cfg(test)]
mod presence_tests {
    use super::{
        apply_default_state, apply_dump_choice, apply_settings_choice, begin_transition,
        identity_matches, is_config_error, legacy_state_path, open_core_unit,
        poll_device_changes, release_unit, requested_identity,
        Answer, Config, Device, DumpComparison, MismatchSlot, ServedIdentity,
        SettingsComparison, StartupSync, TcsSettings, UnitPresence,
    };
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{Arc, Mutex, MutexGuard, RwLock};
    use totalcontrol_core::fireface::abi::{PRODUCT_BABYFACE_CLASSIC, PRODUCT_UCX, PRODUCT_UC_PC};
    use totalcontrol_core::fireface::device::{DeviceIdentity, Model};
    use totalcontrol_core::profile::ProfileId;
    use totalcontrol::backend::{Backend, BlobBackend};
    use totalcontrol::http::ControlRegistry;
    use totalcontrol::core_backend::CoreBackend;
    use totalcontrol::remote_session::RemoteSessions;
    use totalcontrol_core::mock::MockDevice;
    use totalcontrol_core::RmeDevice;

    /// `XDG_DATA_HOME` is process-global, so the state tests run one at a time.
    static STATE_ENV: Mutex<()> = Mutex::new(());

    struct TempData {
        _guard: MutexGuard<'static, ()>,
        old: Option<OsString>,
        pub dir: PathBuf,
    }

    impl TempData {
        fn new(name: &str) -> Self {
            let guard = STATE_ENV.lock().unwrap_or_else(|error| error.into_inner());
            let old = std::env::var_os("XDG_DATA_HOME");
            let dir = std::env::temp_dir().join(format!(
                "totalcontrol-state-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("state test directory");
            std::env::set_var("XDG_DATA_HOME", &dir);
            Self {
                _guard: guard,
                old,
                dir,
            }
        }

        fn data(&self) -> PathBuf {
            self.dir.join("totalcontrol")
        }
    }

    impl Drop for TempData {
        fn drop(&mut self) {
            match &self.old {
                Some(value) => std::env::set_var("XDG_DATA_HOME", value),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn open_mock(
        kind: &str,
        model: Option<&str>,
    ) -> Result<super::Opened, String> {
        let mismatch = Arc::new(MismatchSlot::new());
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        // A first run can publish a startup mismatch (the UC
        // device-settings comparison does against the Total Reset
        // default). No operator answers in a test, so answer every
        // pending question with the TCS-state side, as a first run
        // that writes its default state does.
        let stop = Arc::new(AtomicBool::new(false));
        let answerer = {
            let mismatch = Arc::clone(&mismatch);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    if let Some(pending) = mismatch.current() {
                        let _ = mismatch.answer(Answer::TotalControl, pending.generation);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            })
        };
        let opened =
            open_core_unit(
                kind, model, None, None, None, None, &mismatch, &settings, false, true, false,
                false,
            );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = answerer.join();
        opened
    }

    #[test]
    fn the_legacy_state_path_keeps_the_old_file_name() {
        assert_eq!(
            legacy_state_path("Fireface UCX (1)"),
            totalcontrol_core::workspace::data_dir()
                .join("remote")
                .join("Fireface-UCX-1.bin")
        );
    }

    #[test]
    fn a_missing_state_builds_the_default_and_writes_the_unit_file() {
        let _temp = TempData::new("first-run");
        let opened = open_mock("mock", Some("ucx"))
            .expect("first run opens");
        let key = totalcontrol_core::workspace::unit_key("Fireface UCX (mock)", None);
        let expected = totalcontrol_core::workspace::state_path(&key);
        assert_eq!(opened.state_path.as_deref(), Some(expected.as_path()));
        assert!(expected.is_file(), "default TCS-state was not written");
        let bytes = std::fs::read(&expected).expect("read TCS-state");
        assert!(bytes.starts_with(b"{"), "the TCS-state is not JSON");
    }

    #[test]
    fn a_babyface_classic_first_run_opens_dump_less_and_writes_its_state() {
        let _temp = TempData::new("babyface-first-run");
        let opened = open_mock("mock", Some("babyface_classic"))
            .expect("the mock Babyface-classic serves");
        assert_eq!(opened.served_name, "Babyface-classic (1)");
        let snapshot = opened
            .backend
            .audio_snapshot()
            .expect("the served Babyface-classic reports its model");
        // The snapshot model is the mock's display name; the canonical
        // profile name is the same name without the suffix.
        assert_eq!(
            snapshot.get("model").and_then(|value| value.as_str()),
            Some("Babyface-classic (mock)")
        );
        let key =
            totalcontrol_core::workspace::unit_key("Babyface-classic (mock)", None);
        let expected = totalcontrol_core::workspace::state_path(&key);
        assert_eq!(opened.state_path.as_deref(), Some(expected.as_path()));
        assert!(expected.is_file(), "default TCS-state was not written");
    }

    #[test]
    #[ignore = "long-running all-profile mock loop; run on request with --ignored"]
    fn every_profile_first_run_opens_as_a_mock_and_writes_its_state() {
        // `--core mock --model <slug>` serves any profile with no
        // device contact: the mock opener and the default-state
        // builder resolve through the profile table, so every slug
        // must reach a written state file.
        for profile in totalcontrol_core::profile::ProfileId::ALL {
            let slug = profile.label();
            let _temp = TempData::new(&format!("mock-first-run-{slug}"));
            let opened = open_mock("mock", Some(slug))
                .unwrap_or_else(|error| panic!("mock {slug} serves: {error}"));
            assert!(
                opened.state_path.as_ref().is_some_and(|p| p.is_file()),
                "mock {slug}: default TCS-state was not written"
            );
        }
    }

    #[test]
    fn a_legacy_state_is_migrated_to_the_unit_file() {
        let temp = TempData::new("legacy");
        let data = temp.data();
        let legacy = data.join("remote").join("Fireface-UCX-1.bin");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        apply_default_state(&mut source);
        std::fs::write(&legacy, source.persist_live_state()).unwrap();

        let opened = open_mock("mock", Some("ucx"))
            .expect("legacy state migrates");
        let key = totalcontrol_core::workspace::unit_key("Fireface UCX (mock)", None);
        let expected = totalcontrol_core::workspace::state_path(&key);
        assert_eq!(opened.state_path.as_deref(), Some(expected.as_path()));
        assert!(expected.is_file(), "migrated TCS-state was not written");
        assert!(legacy.is_file(), "the legacy file must be kept");
    }

    #[test]
    fn an_invalid_state_is_replaced_by_the_default() {
        let _temp = TempData::new("invalid");
        let key = totalcontrol_core::workspace::unit_key("Fireface UCX (mock)", None);
        let path = totalcontrol_core::workspace::state_path(&key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not a TCS-state").unwrap();

        let opened = open_mock("mock", Some("ucx"))
            .expect("invalid state recovers");
        assert_eq!(opened.state_path.as_deref(), Some(path.as_path()));
        let bytes = std::fs::read(&path).expect("read recovered state");
        assert!(bytes.starts_with(b"{"), "the invalid file was not replaced");
        assert_ne!(bytes, b"not a TCS-state");
    }

    /// Adopting the mixer group must survive `document()`: the applied scene
    /// rebuilds the model from the device and would otherwise drop the
    /// adopted hardware-input sends.
    #[test]
    fn the_adopted_mixer_sends_survive_the_document() {
        use totalcontrol_core::fireface::protocol::ucx;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split the input pair");
        let state = source.persist_live_state();
        let mut words = std::collections::HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-60));
        words.insert(0x12a1, 0);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words.clone())
            .expect("comparison");
        assert!(
            !comparison.mixer_differences().is_empty(),
            "the fixture must contain a mixer difference"
        );
        comparison.apply_mixer_device();
        let document = comparison.document().expect("document");
        let mut check = DumpComparison::new_with_dump(ProfileId::UcxIf0, &document, words)
            .expect("reload");
        let remaining = check.mixer_differences();
        assert!(
            remaining.is_empty(),
            "the adopted sends are lost from the document: {remaining:?}"
        );
    }

    #[test]
    fn the_startup_answer_adopts_the_device_gain() {
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.device_mut().set_gain(0, 12).expect("set gain");
        let state = source.persist_live_state();
        let mut words = std::collections::HashMap::new();
        words.insert(0x0007, 0);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
        let slot = MismatchSlot::new();
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        let waiting = Arc::new(slot);
        let answers = Arc::clone(&waiting);
        let answer = std::thread::spawn(move || loop {
            if let Some(pending) = answers.current() {
                answers
                    .answer(Answer::Device, pending.generation)
                    .expect("answer");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        });
        apply_dump_choice(
            &mut comparison,
            &waiting,
            None,
            &AtomicBool::new(false),
            StartupSync::Ask,
            "key",
            "Fireface UCX",
            "unit",
            &settings,
        )
        .expect("choice");
        answer.join().expect("answer thread");
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.load_live_state(&document).expect("load");
        assert_eq!(restored.device().inputs()[0].gain, Some(0));
    }

    #[test]
    fn an_always_answer_stores_the_policy_only_when_applied() {
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.device_mut().set_gain(0, 12).expect("set gain");
        let state = source.persist_live_state();
        let mut words = std::collections::HashMap::new();
        words.insert(0x0007, 0);
        let mut comparison =
            DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words).expect("comparison");
        let waiting = Arc::new(MismatchSlot::new());
        let answers = Arc::clone(&waiting);
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        let answer = std::thread::spawn(move || loop {
            if let Some(pending) = answers.current() {
                answers
                    .answer(Answer::AlwaysTotalControl, pending.generation)
                    .expect("answer");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        });
        apply_dump_choice(
            &mut comparison,
            &waiting,
            None,
            &AtomicBool::new(false),
            StartupSync::Ask,
            "key",
            "Fireface UCX",
            "unit",
            &settings,
        )
        .expect("choice");
        answer.join().expect("answer thread");
        assert_eq!(
            settings.lock().unwrap().policy("key"),
            StartupSync::TotalControl
        );
    }

    #[test]
    fn a_uc_device_answer_adopts_the_device_settings() {
        let source = CoreBackend::new(MockDevice::open_uc().expect("mock"));
        let blob = source.persist_live_state();
        let saved_ref = source.device().settings().line_out_ref;
        let device = totalcontrol_core::fireface::device::ReadableState {
            from_word_dump: false,
            clock_source: "Optical".into(),
            line_out_ref: (saved_ref + 1) % 4,
            ..Default::default()
        };
        let mut comparison = SettingsComparison::new(ProfileId::UcPc, &blob, device).expect("comparison");
        let waiting = Arc::new(MismatchSlot::new());
        let answers = Arc::clone(&waiting);
        let seen_group = Arc::new(Mutex::new(String::new()));
        let seen = Arc::clone(&seen_group);
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        let answer = std::thread::spawn(move || loop {
            if let Some(pending) = answers.current() {
                let json = pending.to_json();
                *seen.lock().unwrap() =
                    json["groups"][0]["id"].as_str().unwrap_or("").to_string();
                answers
                    .answer(Answer::Device, pending.generation)
                    .expect("answer");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        });
        let adopted = apply_settings_choice(
            &mut comparison,
            &waiting,
            None,
            &AtomicBool::new(false),
            StartupSync::Ask,
            "key",
            "Fireface UC",
            "unit",
            &settings,
        )
        .expect("choice");
        answer.join().expect("answer thread");
        assert!(adopted);
        assert_eq!(seen_group.lock().unwrap().as_str(), "device_settings");
        assert_eq!(
            comparison.scene().settings.line_out_ref,
            (saved_ref + 1) % 4
        );
    }

    #[test]
    fn a_uc_always_answer_stores_the_unit_policy() {
        let source = CoreBackend::new(MockDevice::open_uc().expect("mock"));
        let blob = source.persist_live_state();
        let saved_ref = source.device().settings().line_out_ref;
        let device = totalcontrol_core::fireface::device::ReadableState {
            from_word_dump: false,
            line_out_ref: (saved_ref + 1) % 4,
            ..Default::default()
        };
        let mut comparison = SettingsComparison::new(ProfileId::UcPc, &blob, device).expect("comparison");
        let waiting = Arc::new(MismatchSlot::new());
        let answers = Arc::clone(&waiting);
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        let answer = std::thread::spawn(move || loop {
            if let Some(pending) = answers.current() {
                answers
                    .answer(Answer::AlwaysTotalControl, pending.generation)
                    .expect("answer");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        });
        let adopted = apply_settings_choice(
            &mut comparison,
            &waiting,
            None,
            &AtomicBool::new(false),
            StartupSync::Ask,
            "key",
            "Fireface UC",
            "unit",
            &settings,
        )
        .expect("choice");
        answer.join().expect("answer thread");
        assert!(!adopted);
        assert_eq!(comparison.scene().settings.line_out_ref, saved_ref);
        assert_eq!(
            settings.lock().unwrap().policy("key"),
            StartupSync::TotalControl
        );
    }

    #[test]
    fn a_shutdown_breaks_the_pending_answer_wait() {
        use super::{wait_pending_answer, MismatchGroup, MismatchItem, PendingMismatch};

        let slot = Arc::new(MismatchSlot::new());
        slot.publish(PendingMismatch::new(
            "Fireface UCX".into(),
            "serial".into(),
            "key".into(),
            vec![MismatchItem {
                group: MismatchGroup::ChannelFx,
                text: "difference".into(),
            }],
        ));
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&shutdown);
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let error = wait_pending_answer(&slot, None, &shutdown)
            .expect_err("shutdown must end the wait");
        stopper.join().expect("stopper thread");
        assert!(error.contains("shutdown"), "{error}");
        assert!(!slot.is_pending());
    }

    #[test]
    fn a_cleared_question_ends_the_pending_answer_wait() {
        use super::{wait_pending_answer, MismatchGroup, MismatchItem, PendingMismatch};

        let slot = MismatchSlot::new();
        slot.publish(PendingMismatch::new(
            "Fireface UCX".into(),
            "serial".into(),
            "key".into(),
            vec![MismatchItem {
                group: MismatchGroup::ChannelFx,
                text: "difference".into(),
            }],
        ));
        slot.clear();
        let shutdown = AtomicBool::new(false);
        let error = wait_pending_answer(&slot, None, &shutdown)
            .expect_err("a cleared question must end the wait");
        assert!(error.contains("cleared"), "{error}");
    }

    #[test]
    fn a_unit_is_matched_by_its_serial() {
        let identity = ServedIdentity::Fireface(DeviceIdentity {
            model: Model::Ucx,
            serial: "unit".into(),
        });
        assert!(identity_matches(&identity, "unit", 0));
        assert!(!identity_matches(&identity, "other", PRODUCT_UCX));
        let identity = ServedIdentity::BabyfaceClassic {
            serial: "unit".into(),
        };
        assert!(identity_matches(&identity, "unit", 0));
        assert!(!identity_matches(&identity, "other", PRODUCT_BABYFACE_CLASSIC));
    }

    #[test]
    fn a_unit_without_a_serial_is_matched_by_its_product() {
        let identity = ServedIdentity::Fireface(DeviceIdentity {
            model: Model::Ucx,
            serial: String::new(),
        });
        assert!(identity_matches(&identity, "", PRODUCT_UCX));
        assert!(!identity_matches(&identity, "", PRODUCT_UC_PC));
        let identity = ServedIdentity::Fireface(DeviceIdentity {
            model: Model::Uc,
            serial: String::new(),
        });
        assert!(identity_matches(&identity, "", PRODUCT_UC_PC));
        assert!(!identity_matches(&identity, "", PRODUCT_UCX));
        let identity = ServedIdentity::BabyfaceClassic {
            serial: String::new(),
        };
        assert!(identity_matches(&identity, "", PRODUCT_BABYFACE_CLASSIC));
        assert!(!identity_matches(&identity, "", PRODUCT_UCX));
    }

    #[test]
    fn a_command_line_error_is_not_a_waiting_unit() {
        assert!(is_config_error("cannot open fireface: unknown Fireface model x"));
        assert!(is_config_error(
            "--device 'Fireface UC (1)' does not match the opened unit 'Fireface UCX (1)'"
        ));
        assert!(!is_config_error(
            "cannot open fireface: No RME device found matching: Fireface UCX"
        ));
        assert!(!is_config_error("cannot load state /state: typed mixer has an unknown field key x"));
    }

    #[test]
    fn a_server_without_the_tray_is_refused() {
        use super::require_tray_at;
        let dir = std::env::temp_dir().join(format!("tc-tray-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("totalcontrol-server.sock");
        // Nothing listening: refused with the tray instruction.
        let _ = std::fs::remove_file(&path);
        let error = require_tray_at(&path).expect_err("no tray, no server");
        assert!(error.contains("tray is not running"), "{error}");
        assert!(error.contains("--no-tray"), "{error}");
        // A listening tray socket satisfies the requirement.
        let _listener = std::os::unix::net::UnixListener::bind(&path).expect("bind tray socket");
        require_tray_at(&path).expect("answering tray socket");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn the_gui_relaunch_waits_out_the_backoff_on_the_same_adoption() {
        use super::{gui_exit_is_secondary, gui_relaunch_due};
        use std::time::{Duration, Instant};
        // No device served: never automatic.
        let now = Instant::now();
        assert!(!gui_relaunch_due("", "", now, now));
        assert!(!gui_relaunch_due("Fireface UCX (1)", "", now, now));
        // A new adoption launches at once; the same adoption waits for
        // the backoff, then relaunches its crashed child.
        assert!(gui_relaunch_due("", "Fireface UCX (1)", now, now));
        assert!(!gui_relaunch_due(
            "Fireface UCX (1)",
            "Fireface UCX (1)",
            now + Duration::from_secs(5),
            now
        ));
        assert!(gui_relaunch_due(
            "Fireface UCX (1)",
            "Fireface UCX (1)",
            now,
            now
        ));
        assert!(gui_relaunch_due(
            "Fireface UCX (1)",
            "Fireface UC (1)",
            now + Duration::from_secs(5),
            now
        ));
        // A successful exit within two seconds is a secondary launch
        // against a running GUI; anything else is the owned child.
        assert!(gui_exit_is_secondary(true, Duration::from_millis(200)));
        assert!(!gui_exit_is_secondary(true, Duration::from_secs(30)));
        assert!(!gui_exit_is_secondary(false, Duration::from_millis(200)));
    }

    #[test]
    fn only_one_ownership_transition_runs_at_a_time() {
        let switching = AtomicBool::new(false);
        let guard = begin_transition(&switching).expect("first transition");
        assert!(begin_transition(&switching).is_err());
        drop(guard);
        assert!(begin_transition(&switching).is_ok());
    }

    #[test]
    fn releasing_a_unit_stops_advertising_and_drops_the_handle() {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        let served = Arc::new(RwLock::new(Device {
            name: "Fireface UCX (1)".into(),
            id: 1,
        }));
        let state_path = Arc::new(Mutex::new(None));
        let epoch = Arc::new(AtomicU64::new(0));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let control = Arc::new(Mutex::new(ControlRegistry::new()));
        let presence = Arc::new(Mutex::new(Some(UnitPresence {
            card: 0,
            identity: ServedIdentity::Fireface(DeviceIdentity {
                model: Model::Ucx,
                serial: "unit".into(),
            }),
        })));
        let present = Arc::new(AtomicBool::new(true));
        let switching = Arc::new(AtomicBool::new(false));

        release_unit(
            &backend,
            &served,
            &state_path,
            &epoch,
            &remote,
            &control,
            &presence,
            &present,
            &switching,
        )
        .expect("release");

        assert!(!present.load(std::sync::atomic::Ordering::SeqCst));
        assert!(presence.lock().unwrap().is_none());
        assert!(epoch.load(std::sync::atomic::Ordering::SeqCst) > 0);
    }

    #[test]
    fn a_device_side_change_reaches_the_remote_log_through_one_drain_step() {
        let mut core = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Seed the poll baseline before opening the link cursor.
        let _ = core.poll_changes();
        let mut remote = RemoteSessions::new();
        let (link_id, _cursor) = remote.link_open();

        // A device-side change: the hardware output level moved without a
        // client write (front panel, ARC standalone execution).
        core.device_mut().outputs_mut()[0].volume = 0.1;
        let mut backend: Box<dyn Backend> = Box::new(core);

        poll_device_changes(&mut *backend, &mut remote);

        let (_base, revision, changed) = remote.link_take(link_id).expect("link cursor");
        assert!(revision > 0);
        assert!(!changed.is_empty());
    }

    #[test]
    fn an_unknown_model_flag_is_an_error_not_a_fallthrough() {
        // Generic-audit §C.2: an unknown `--model` must not silently
        // fall through to stored or tray selection.
        let config = Config::parse(["--core", "fireface", "--model", "ufx_iv"].into_iter().map(str::to_string))
            .expect("parse");
        assert!(requested_identity(&config).is_err());
        let auto = Config::parse(["--core", "fireface", "--model", "auto"].into_iter().map(str::to_string))
            .expect("parse");
        assert!(requested_identity(&auto).expect("auto").is_none());
        let uc = Config::parse(["--core", "fireface", "--model", "uc"].into_iter().map(str::to_string))
            .expect("parse");
        assert_eq!(
            requested_identity(&uc).expect("uc").expect("identity"),
            ServedIdentity::Fireface(DeviceIdentity {
                model: Model::Uc,
                serial: String::new(),
            })
        );
        let bf = Config::parse(["--core", "fireface", "--model", "babyface_classic"].into_iter().map(str::to_string))
            .expect("parse");
        assert_eq!(
            requested_identity(&bf).expect("bf").expect("identity"),
            ServedIdentity::BabyfaceClassic {
                serial: String::new()
            }
        );
    }
}
