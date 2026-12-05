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
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use log::info;

use totalcontrol_server::backend::{Backend, BlobBackend};
use totalcontrol_server::core_backend::Device as CoreDevice;
use totalcontrol_server::http::{self, Device};
use totalcontrol_server::live_state;
use totalcontrol_server::record::{parse_key, Key};
use totalcontrol_server::remote_client::{Client, ProbeStep};
use totalcontrol_server::remote_session::{self, RemoteSessions};
use totalcontrol_server::udp;

const USAGE: &str = "\
totalcontrol-server — serve one device model to TotalMix Remote

    --core <device>   serve a totalcontrol-core device (mock, fireface)
    --model <name>    Fireface model for --core fireface: ucx, uc, auto
    --serial <id>     select one physical unit by serial with --model
    --state <path>    seed the live state from a captured blob; with --core,
                      the live state is saved per unit under <data>/remote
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
    --get <key>       print one record value (8 hex digits)
    --set <key> <v>   write one record and wait for the state
    --wait-ms <n>     set confirmation timeout (default: 5000)
    --dump-state <path>  write the fetched state blob
    --probe <path>    client mode: apply each key value [label] line
    --probe-pause-ms <n>  pause between probe steps (default: 300)
    --probe-hold-ms <n>  pause after a probe write, before its restore
    --no-session-wait  development: do not wait for the first state delta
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
    meters: Option<PathBuf>,
    reply_port: Option<u16>,
    extra: Option<PathBuf>,
    connect: Option<String>,
    connect_port: u16,
    host_port: u16,
    get: Option<Key>,
    set: Option<(Key, f32)>,
    wait_ms: u64,
    dump_state: Option<PathBuf>,
    probe: Option<PathBuf>,
    probe_pause_ms: u64,
    probe_hold_ms: u64,
    no_session_wait: bool,
    dump_after: Option<PathBuf>,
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
            meters: None,
            reply_port: None,
            extra: None,
            connect: None,
            connect_port: 7009,
            host_port: 7009,
            get: None,
            set: None,
            wait_ms: 5000,
            dump_state: None,
            probe: None,
            probe_pause_ms: 300,
            probe_hold_ms: 0,
            no_session_wait: false,
            dump_after: None,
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
                "--http" => config.http = value()?,
                "--udp" => config.udp = value()?,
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
                "--dump-after" => config.dump_after = Some(PathBuf::from(value()?)),
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(config)
    }
}

fn run_client(config: &Config, host: &str) -> Result<(), String> {
    let mut client = Client::connect_with_wait(
        host,
        config.connect_port,
        config.host_port,
        config.device.as_deref(),
        !config.no_session_wait,
    )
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

/// The live state file for one served device.
fn default_state_path(device_name: &str) -> PathBuf {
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

/// Write the live state through a sibling temporary and a rename.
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

/// Save the live state at most once a minute, immediately on a client
/// disconnect, and one last time on shutdown.
/// One open unit: its backend, the name the Remote client sees, and the
/// state file it is persisted to.
struct Opened {
    backend: Box<dyn Backend>,
    served_name: String,
    state_path: Option<PathBuf>,
}

/// Open a core unit and load its state.  The same path serves startup and a
/// switch, so both reach the same verified state.
fn open_core_unit(
    kind: &str,
    model: Option<&str>,
    serial: Option<&str>,
    device_override: Option<&str>,
    extra_path: Option<&Path>,
    seed: Option<&Path>,
) -> Result<Opened, String> {
    let device = CoreDevice::open_identity(kind, model, serial)
        .map_err(|error| format!("cannot open {kind}: {error}"))?;
    info!("device: {kind}");
    let opened_name = device.default_name();
    let extra = extra_path
        .and_then(|path| std::fs::read(path).ok())
        .map(|blob| {
            // The profile supplies the block 3 and block 5 records that the
            // serializer does not model: static settings, names and preset
            // payload.  Values already emitted from the model or the live
            // state win.
            totalcontrol_server::record::decode_records(&blob)
                .into_iter()
                .filter(|(key, _)| {
                    let element = key[2] as u16 | (key[3] as u16) << 8;
                    matches!((element >> 12) & 0x7, 3 | 5)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    info!("profile: {} extra record(s)", extra.len());
    let mut backend = device.backend_with(extra);
    let served_name = device_override
        .map(str::to_string)
        .unwrap_or(opened_name);
    let default_path = default_state_path(&served_name);
    let load_path = seed.map(Path::to_path_buf).unwrap_or_else(|| default_path.clone());
    let blob = std::fs::read(&load_path).map_err(|error| {
        format!(
            "cannot read state {}: {error}\nPass --state <blob> to seed the daemon state.",
            load_path.display()
        )
    })?;
    let changed = backend
        .load_live_state(&blob)
        .map_err(|error| format!("cannot load state {}: {error}", load_path.display()))?;
    info!(
        "state: {} changed record(s) from {}",
        changed.len(),
        load_path.display()
    );
    backend.write_full_mixer();
    if load_path != default_path {
        match write_state_atomic(&default_path, &backend.persist_live_state()) {
            Ok(()) => info!("state: seeded {}", default_path.display()),
            Err(error) => log::warn!("state seed failed: {error}"),
        }
    }
    Ok(Opened {
        backend,
        served_name,
        state_path: Some(default_path),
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
fn switch_unit(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    served: &Arc<RwLock<Device>>,
    state_path: &Arc<Mutex<Option<PathBuf>>>,
    session_epoch: &AtomicU64,
    remote: &Arc<Mutex<RemoteSessions>>,
    kind: &str,
    extra: Option<&Path>,
    model: &str,
    serial: Option<&str>,
) -> Result<(), String> {
    // Save the outgoing unit to its own file before its device is released.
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
    // The open takes seconds; keep the backend lock free so the listener
    // keeps answering while the unit is prepared.
    let opened = open_core_unit(kind, Some(model), serial, None, extra, None)?;
    // Announce the switch before the swap.  The UDP loop sees the new epoch,
    // closes every live session with 0x11, and drops the datagram racing with
    // the switch.  A set queued for the old unit is dropped by the apply
    // worker, including one that reaches the backend lock after the swap.
    // The served name and the backend swap together so a state fetch cannot
    // see the new model under the old device name.
    let epoch = session_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    {
        let mut device = served.write().map_err(|_| "the device lock is poisoned".to_string())?;
        let mut guard = backend
            .lock()
            .map_err(|_| "the device lock is poisoned".to_string())?;
        *guard = opened.backend;
        device.name = opened.served_name;
        device.id = new_device_id();
        if let Ok(mut remote) = remote.lock() {
            remote.reset_for(epoch);
        }
        info!("switched to {} as id {}", device.name, device.id);
    }
    if let Ok(mut path) = state_path.lock() {
        *path = opened.state_path;
    }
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
) -> totalcontrol_server::settings::SwitchFn {
    Arc::new(move |model: &str, serial: Option<&str>| {
        let Some(kind) = kind.as_deref() else {
            return Err("this daemon serves a captured state, not a device".into());
        };
        let result = switch_unit(
            &backend,
            &served,
            &state_path,
            &session_epoch,
            &remote,
            kind,
            extra.as_deref(),
            model,
            serial,
        );
        if result.is_ok() {
            // A control session belongs to the old unit.  The UDP loop
            // closes its own sessions when it sees the epoch.
            if let Ok(mut control) = control.lock() {
                control.close_all();
            }
        }
        result
    })
}

fn spawn_state_saver(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    path: Arc<Mutex<Option<PathBuf>>>,
    save_now: Arc<AtomicBool>,
    udp_stop: Arc<AtomicBool>,
    udp_done: Arc<AtomicBool>,
    control: Arc<Mutex<http::ControlRegistry>>,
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
            // The served unit can change under the saver; the current path
            // follows the current unit.
            let current = path.lock().ok().and_then(|path| path.clone());
            let Some(current) = current else {
                thread::sleep(Duration::from_millis(500));
                continue;
            };
            let forced = save_now.swap(false, Ordering::Relaxed);
            // A unit switch starts a new backend and a new file.  Snapshot it
            // even when its generation happens to match the outgoing unit.
            if last_path.as_ref() != Some(&current) {
                last_generation = None;
                last_path = Some(current.clone());
            }
            // Take the snapshot under the lock.  The generation is read in the
            // same critical section, so a concurrent change cannot be missed.
            // The JSON encoding runs after the lock is released.
            let snapshot = match backend.lock() {
                Ok(backend) => {
                    let generation = backend.live_state_generation();
                    let dirty = generation
                        .map_or(true, |generation| Some(generation) != last_generation);
                    if dirty && (forced || last_save.elapsed() >= interval) {
                        Some((generation, backend.live_state_snapshot()))
                    } else {
                        None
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
            if SHUTDOWN.load(Ordering::SeqCst) {
                // Close every live session with 0x11 on both channels before
                // the process exits.  The UDP loop closes its sessions on
                // the next read timeout; the TCP control connections are
                // closed here, synchronously.  Then save and exit.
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
                if let Ok(backend) = backend.lock() {
                    let blob =
                        live_state::encode_snapshot(backend.live_state_snapshot());
                    if blob != last {
                        let _ = write_state_atomic(&current, &blob);
                    }
                }
                std::process::exit(0);
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let config = match Config::parse(env::args().skip(1)) {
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

    let opened = if let Some(kind) = &config.core {
        match open_core_unit(
            kind,
            config.model.as_deref(),
            config.serial.as_deref(),
            config.device.as_deref(),
            config.extra.as_deref(),
            config.state.as_deref(),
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
                }
            }
        }
    };
    let backend = Arc::new(Mutex::new(opened.backend));
    let served = Arc::new(RwLock::new(Device {
        name: opened.served_name,
        id: config.id,
    }));
    let state_path = Arc::new(Mutex::new(opened.state_path));
    let save_now = Arc::new(AtomicBool::new(false));
    let udp_stop = Arc::new(AtomicBool::new(false));
    let udp_done = Arc::new(AtomicBool::new(false));
    let session_epoch = Arc::new(AtomicU64::new(0));
    let state_fetch_waiting = Arc::new(AtomicUsize::new(0));
    let apply_barrier = Arc::new(remote_session::ApplyBarrier::new());
    let control = Arc::new(Mutex::new(http::ControlRegistry::new()));
    let remote = Arc::new(Mutex::new(RemoteSessions::new()));
    let _session_ticker = remote_session::spawn_ticker(
        Arc::clone(&remote),
        Arc::new(AtomicBool::new(false)),
    );
    install_signal_handlers();
    if state_path
        .lock()
        .map(|path| path.is_some())
        .unwrap_or(false)
    {
        spawn_state_saver(
            Arc::clone(&backend),
            Arc::clone(&state_path),
            Arc::clone(&save_now),
            Arc::clone(&udp_stop),
            Arc::clone(&udp_done),
            Arc::clone(&control),
        );
    }
    totalcontrol_server::settings::serve(
        Arc::clone(&backend),
        config.http.clone(),
        Arc::clone(&remote),
        switch_callback(
            config.core.clone(),
            config.extra.clone(),
            Arc::clone(&backend),
            Arc::clone(&served),
            Arc::clone(&state_path),
            Arc::clone(&session_epoch),
            Arc::clone(&remote),
            Arc::clone(&control),
        ),
    );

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

    http::serve(
        listener,
        backend,
        served,
        remote,
        state_fetch_waiting,
        apply_barrier,
        control,
    );
    let _ = udp_thread.join();
}
