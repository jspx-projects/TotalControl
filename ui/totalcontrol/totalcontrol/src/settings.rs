//! TotalControl Server's settings endpoint.
//!
//! TCS owns the device, so the settings dialogs ask TCS for the device facts
//! and audio settings instead of opening the unit a second time.  This
//! endpoint exposes the settings TCS can already read and write.  It is a
//! Unix socket carrying one JSON request and one JSON response per line:
//!
//! ```text
//! {"op":"get"}                      -> {"ok":true,"device":{...}}
//! {"op":"set","change":{...}}       -> {"ok":true,"device":{...}}
//! {"op":"switch","model":"uc"}      -> {"ok":true,"device":{...}}
//! {"op":"mismatch","choice":"..."}  -> {"ok":true}
//! ```
//!
//! While a startup mismatch is pending, `get` returns `ok:false` with a
//! `mismatch` object and no device.  The answer op is accepted while the open
//! transition is blocked waiting for it.
//!
//! A switch replaces the device under the live HTTP and UDP listeners, so
//! the Remote client keeps its session and ports.  The daemon process does
//! not restart.
//!
//! The socket lives in the user's runtime directory and is reachable only by
//! the same user.  A change that the device refuses returns `ok:false` with
//! the reason; the device and the snapshot stay unchanged.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use log::{info, warn};
use serde_json::{json, Value};

use crate::backend::Backend;
use crate::mismatch::{Answer, Slot as MismatchSlot};
use crate::remote_session::RemoteSessions;
use crate::tcs_settings::Settings as TcsSettings;
use totalcontrol_core::audio_path::{self, PcmOwner};
use totalcontrol_core::pw_clock;

/// `$XDG_RUNTIME_DIR/totalcontrol/settings.sock`, next to the other
/// per-session TotalControl files.
///
/// A mock run uses `settings-mock.sock`, so a development server never owns
/// the hardware server's endpoint and never appears as the connected unit.
pub fn socket_path(simulated: bool) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let name = if simulated {
        "settings-mock.sock"
    } else {
        "settings.sock"
    };
    Some(base.join("totalcontrol").join(name))
}

/// Whether this server process is a mock.  Set once when the settings
/// endpoint starts; every response carries it so a client can tell a mock
/// from a unit.
static SIMULATED: AtomicBool = AtomicBool::new(false);

/// Switch the served unit.  The callback opens the unit and swaps the
/// backend, the served name and the state path; the listener sockets stay.
pub type SwitchFn = Arc<dyn Fn(&str, Option<&str>) -> Result<(), String> + Send + Sync>;

/// Claim the settings socket without taking it from a live server.
///
/// A standalone `totalcontrol-server` used for a mock or a second unit must
/// not replace the daemon's settings endpoint: the settings dialog would then
/// describe the second server's unit while the tray still serves the first.
/// A refused connection means a stale socket from an earlier crash, which is
/// safe to remove.  A successful connection means another server owns it.
fn claim_socket(path: &Path) -> std::io::Result<UnixListener> {
    match UnixStream::connect(path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another settings server owns this socket",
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

/// Answer settings requests for the whole server run.
#[allow(clippy::too_many_arguments)]
pub fn serve(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    endpoint: String,
    remote: Arc<Mutex<RemoteSessions>>,
    on_switch: SwitchFn,
    present: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    mismatch: Arc<MismatchSlot>,
    settings: Arc<Mutex<TcsSettings>>,
    sync_error: Arc<Mutex<Option<String>>>,
    gui_error: Arc<Mutex<Option<String>>>,
    writers: crate::link::Writers,
    simulated: bool,
) {
    SIMULATED.store(simulated, Ordering::SeqCst);
    let Some(path) = socket_path(simulated) else {
        warn!("settings: no XDG_RUNTIME_DIR, settings dialogs cannot connect");
        return;
    };
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            warn!("settings: cannot create {}: {error}", parent.display());
            return;
        }
    }
    let listener = match claim_socket(&path) {
        Ok(listener) => listener,
        Err(error) => {
            warn!(
                "settings: cannot claim {}: {error}; leaving it to the running daemon",
                path.display()
            );
            return;
        }
    };
    info!("settings: listening on {}", path.display());
    std::thread::Builder::new()
        .name("totalcontrol-settings".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                // A switch or a pending-mismatch answer blocks its own
                // connection.  Every request gets its own thread so `get`
                // and the answer stay reachable while an open is waiting.
                let backend = Arc::clone(&backend);
                let endpoint = endpoint.clone();
                let remote = Arc::clone(&remote);
                let on_switch = Arc::clone(&on_switch);
                let present = Arc::clone(&present);
                let last_error = Arc::clone(&last_error);
                let mismatch = Arc::clone(&mismatch);
                let settings = Arc::clone(&settings);
                let sync_error = Arc::clone(&sync_error);
                let gui_error = Arc::clone(&gui_error);
                let writers = Arc::clone(&writers);
                std::thread::Builder::new()
                    .name("totalcontrol-settings-request".into())
                    .spawn(move || {
                        answer(
                            stream,
                            &backend,
                            &endpoint,
                            &remote,
                            &on_switch,
                            &present,
                            &last_error,
                            &mismatch,
                            &settings,
                            &sync_error,
                            &gui_error,
                            &writers,
                        );
                    })
                    .ok();
            }
        })
        .ok();
}

/// One request line, one response line.
#[allow(clippy::too_many_arguments)]
fn answer(
    stream: UnixStream,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    endpoint: &str,
    remote: &Arc<Mutex<RemoteSessions>>,
    on_switch: &SwitchFn,
    present: &Arc<AtomicBool>,
    last_error: &Arc<Mutex<Option<String>>>,
    mismatch: &Arc<MismatchSlot>,
    settings: &Arc<Mutex<TcsSettings>>,
    sync_error: &Arc<Mutex<Option<String>>>,
    gui_error: &Arc<Mutex<Option<String>>>,
    writers: &crate::link::Writers,
) {
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let response = respond(
        &line,
        backend,
        endpoint,
        remote,
        on_switch,
        present,
        last_error,
        mismatch,
        settings,
        sync_error,
        gui_error,
        writers,
    );
    let mut stream = stream;
    let _ = stream.write_all(response.to_string().as_bytes());
    let _ = stream.write_all(b"\n");
}

/// The no-device reason, preferring the last failed transition.
fn no_device_error(last_error: &Arc<Mutex<Option<String>>>) -> String {
    last_error
        .lock()
        .ok()
        .and_then(|error| error.clone())
        .unwrap_or_else(|| "this server has no device".to_string())
}

/// The served unit's ALSA card id, when the device reports one.
pub fn served_card_id(backend: &Arc<Mutex<Box<dyn Backend>>>) -> Option<String> {
    served_card_and_run_seq(backend).0
}

/// The served unit's card id and driver engine-run epoch (`run_seq`)
/// from one audio snapshot.  A `run_seq` bump means the unit reloaded
/// its stored mixer state (stream prepare, recovery, resume); the
/// engine loop reapplies the model scene on it, as the GUI does.
pub fn served_card_and_run_seq(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
) -> (Option<String>, Option<u32>) {
    backend
        .lock()
        .ok()
        .and_then(|backend| backend.audio_snapshot())
        .map(|snapshot| {
            let card_id = snapshot
                .get("card_id")
                .and_then(Value::as_str)
                .filter(|card| !card.is_empty())
                .map(str::to_string);
            let run_seq = snapshot
                .get("diagnostics")
                .and_then(|diagnostics| diagnostics.get("run_seq"))
                .and_then(Value::as_u64)
                .map(|value| value as u32);
            (card_id, run_seq)
        })
        .unwrap_or_default()
}

/// Land a desired quantum by activating the graph at the target.
///
/// The caller writes `clock.quantum` first and calls this only while no
/// stream runs (idle changes only). A conductor, a global force, a source
/// that sets its own `node.latency`, or an external owner keeps the quantum;
/// the stored value then applies at the next start. Returns true only when
/// the PCM confirmed the new period.
pub fn apply_quantum_transfer(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    quantum: u32,
) -> bool {
    let Some(card_id) = served_card_id(backend) else {
        return false;
    };
    let owner = pw_clock::card_pcm_status(&card_id)
        .and_then(|status| status.owner_pid)
        .and_then(pw_clock::process_comm);
    let path = audio_path::classify(PcmOwner::from_comm(owner.as_deref()), None);
    if path.is_external() {
        return false;
    }
    let clock = pw_clock::read();
    let source_latency = pw_clock::playback_sources()
        .is_some_and(|list| list.iter().any(|source| source.latency > 0));
    let conducting = source_latency
        || clock.as_ref().is_some_and(|clock| clock.force_quantum > 0)
        || pw_clock::conductors()
            .unwrap_or_default()
            .iter()
            .any(|conductor| conductor.forces_quantum() || conductor.lock_quantum);
    if conducting {
        return false;
    }
    let confirmed = pw_clock::capture_reprepare_with_period(&card_id, Some(quantum));
    if !confirmed {
        log::warn!("the quantum transfer did not confirm {quantum} samples");
    }
    confirmed
}

/// Whether the allowed-rates list must be written to `wanted`. `Some` is
/// the list to write. The live list already equal to `wanted` needs no
/// write, whatever TCS wrote before. `written` is the list TCS last
/// wrote; it never suppresses a needed write.
pub fn allowed_rates_to_write(
    current: &[u32],
    _written: Option<&[u32]>,
    wanted: &[u32],
) -> Option<Vec<u32>> {
    if current == wanted {
        None
    } else {
        Some(wanted.to_vec())
    }
}

/// The saved list to restore at shutdown, if any. Restoration happens
/// only while the live list is still the list TCS wrote (`written`) and
/// TCS saved a replaced list (`saved`). A list another writer changed
/// after TCS is never overwritten.
pub fn allowed_rates_to_restore(
    live: Option<&[u32]>,
    written: Option<&[u32]>,
    saved: Option<&[u32]>,
) -> Option<Vec<u32>> {
    match (live, written, saved) {
        (Some(live), Some(written), Some(saved)) if live == written => Some(saved.to_vec()),
        _ => None,
    }
}

/// The scheduling-policy period for one engine-service pass.
///
/// While a PCM runs, the running period is the pin: the SPA ALSA node keeps
/// its last negotiated period as `api.alsa.period-size`, and pinning that
/// same value re-asserts the running geometry without a quantum jump at the
/// next re-prepare. Pinning the stored desired quantum instead makes the
/// period collapse to the stored value (below the pitch-safe minimum when
/// the stored value is old) whenever the graph re-prepares between tracks.
///
/// While idle, the pin is the stored desired quantum raised to the
/// pitch-safe minimum at `rate` (the automatic-adoption floor), rounded up
/// to a multiple of the largest period floor in the envelope: the next
/// start may open at any rate, and a pin that is a whole URB at the desired
/// rate only (96 at 44.1 kHz) is rejected by the driver at 2x/4x rates,
/// which stalls the graph open entirely. `0` means no pin can be derived.
pub fn policy_period(
    caps: &audio_path::RateCaps,
    rate: u32,
    running_period: Option<u32>,
    desired: Option<u32>,
) -> u32 {
    if let Some(period) = running_period.filter(|period| *period > 0) {
        return period;
    }
    if rate == 0 {
        return 0;
    }
    let floor = caps.pitch_safe_quantum(rate);
    let quantum = match desired {
        Some(q) if q >= floor => q,
        Some(_) => floor,
        None => return 0,
    };
    let step = caps
        .rates()
        .iter()
        .map(|&r| caps.period_floor(r))
        .max()
        .unwrap_or(1)
        .max(1);
    quantum.div_ceil(step) * step
}

/// The default desired quantum when the user has stored none: 512 frames
/// when the driver accepts it at `rate`, else the pitch-safe minimum.
/// The default is a system choice, so it carries the safe buffer.
fn default_quantum(caps: &audio_path::RateCaps, rate: u32) -> u32 {
    if caps.quantum_allowed(rate, 512) {
        512
    } else {
        caps.pitch_safe_quantum(rate)
    }
}

/// Raise the stored desired quantum to the pitch-safe minimum for `rate`
/// when TCS owns the quantum. This runs on automatic adoption (the
/// source-rate lock switching on), so the floor is the safe 2 ms minimum,
/// not the discretionary 1 ms stability minimum. Returns the quantum the
/// running PCM must adopt.
///
/// A conductor, a global quantum force or a source that sets `node.latency`
/// keeps its own value. The stored desired value is raised and persisted, so
/// the picker and the next graph agree. With nothing stored, the target is
/// the 512-frame default.
pub fn ensure_safe_quantum(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &mut TcsSettings,
    rate: u32,
    rate_changed: bool,
) -> Option<u32> {
    if rate == 0 {
        return None;
    }
    let clock = pw_clock::read()?;
    if clock.force_quantum > 0 {
        return None;
    }
    if pw_clock::conductors()
        .unwrap_or_default()
        .iter()
        .any(|conductor| conductor.forces_quantum() || conductor.lock_quantum)
    {
        return None;
    }
    if pw_clock::playback_sources()
        .is_some_and(|list| list.iter().any(|source| source.latency > 0))
    {
        return None;
    }
    let card_id = served_card_id(backend)?;
    let caps = audio_path::RateCaps::for_card(&card_id)?;
    let desired = settings.desired_quantum();
    let floor = caps.pitch_safe_quantum(rate);
    let target_candidate = desired
        .filter(|q| *q >= floor)
        .unwrap_or_else(|| default_quantum(&caps, rate));
    let running_low = pw_clock::card_stream(&card_id)
        .is_some_and(|stream| stream.period != target_candidate);
    if !rate_changed && desired.is_some_and(|q| q >= floor) && !running_low {
        return None;
    }
    let target = match desired {
        Some(q) if q >= floor => q,
        Some(_) => floor,
        None => default_quantum(&caps, rate),
    };
    if desired != Some(target) {
        settings.set_desired_quantum(Some(target));
        if let Err(error) = settings.save() {
            log::warn!("tcs settings write failed: {error}");
        }
    }
    if let Err(error) = pw_clock::set_default_quantum(target) {
        log::warn!("the engine service could not raise the quantum: {error}");
        return None;
    }
    Some(target)
}

/// Adopt a running rate change into the stored defaults (Option 1: a source
/// rate switch never bumps the running graph).
///
/// The running rate becomes the desired rate and the graph default. The
/// stored desired quantum is raised to the new pitch-safe minimum when TCS
/// owns the quantum — adoption is automatic, so it carries the safe
/// buffer, not a discretionary 1 ms choice made at the old rate. The
/// raised value is persisted but the `clock.quantum`
/// default is written only while no stream runs, so the running target
/// quantum is not disturbed mid-playback. The scheduling policy props are
/// left for the caller's policy pass, which sizes the next re-prepare.
/// Returns the stored desired quantum after adoption.
pub fn adopt_running_rate(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &mut TcsSettings,
    rate: u32,
) -> Option<u32> {
    if rate == 0 {
        return None;
    }
    let external_clock = backend
        .lock()
        .ok()
        .and_then(|backend| backend.audio_snapshot())
        .and_then(|snapshot| {
            snapshot
                .get("clock_source")
                .and_then(Value::as_str)
                .map(|source| source != "Internal")
        })
        .unwrap_or(false);
    if external_clock {
        return None;
    }
    settings.set_desired_rate(Some(rate));
    if let Err(error) = pw_clock::set_default_rate(rate) {
        log::warn!("adopting the running rate as the default failed: {error}");
    }
    let card_id = served_card_id(backend)?;
    let running = pw_clock::card_stream(&card_id).is_some();
    let owns_quantum = pw_clock::read().is_some_and(|clock| clock.force_quantum == 0)
        && !pw_clock::conductors()
            .unwrap_or_default()
            .iter()
            .any(|conductor| conductor.forces_quantum() || conductor.lock_quantum)
        && !pw_clock::playback_sources()
            .is_some_and(|list| list.iter().any(|source| source.latency > 0));
    if !owns_quantum {
        if let Err(error) = settings.save() {
            log::warn!("tcs settings write failed: {error}");
        }
        return settings.desired_quantum();
    }
    let caps = audio_path::RateCaps::for_card(&card_id)?;
    let floor = caps.pitch_safe_quantum(rate);
    let stored = settings.desired_quantum();
    let target = match stored {
        Some(q) if q >= floor => q,
        Some(_) => floor,
        None => default_quantum(&caps, rate),
    };
    if stored != Some(target) {
        settings.set_desired_quantum(Some(target));
    }
    if let Err(error) = settings.save() {
        log::warn!("tcs settings write failed: {error}");
    }
    if !running {
        if let Err(error) = pw_clock::set_default_quantum(target) {
            log::warn!("writing the adopted quantum default failed: {error}");
        }
    }
    Some(target)
}

/// Apply a desired/default rate on the detected path.
///
/// With PipeWire present the rate is the graph default. With no sound server
/// on the internal clock it is the device `SET_RATE`. While an owner holds
/// the PCM, or a node conducts the rate, the value is stored and the owner
/// keeps the actual rate.
pub fn apply_desired_rate(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    rate: u32,
) -> Result<(), String> {
    if rate == 0 {
        return Ok(());
    }
    let external_clock = backend
        .lock()
        .ok()
        .and_then(|backend| backend.audio_snapshot())
        .and_then(|snapshot| {
            snapshot
                .get("clock_source")
                .and_then(Value::as_str)
                .map(|source| source != "Internal")
        })
        .unwrap_or(false);
    if external_clock {
        return Ok(());
    }
    let card_id = served_card_id(backend);
    let owner = card_id
        .as_deref()
        .and_then(pw_clock::card_pcm_status)
        .and_then(|status| status.owner_pid)
        .and_then(pw_clock::process_comm);
    let owner = PcmOwner::from_comm(owner.as_deref());
    let conducting = pw_clock::conductors()
        .unwrap_or_default()
        .iter()
        .any(|conductor| conductor.forces_rate() || conductor.lock_rate);
    let running = card_id.as_deref().and_then(pw_clock::card_stream).is_some();
    if owner != PcmOwner::Idle || running || conducting {
        return Ok(());
    }
    if pw_clock::read().is_some() {
        pw_clock::set_default_rate(rate)
            .map_err(|error| format!("setting the graph default rate failed: {error}"))?;
        if pw_clock::read().map(|clock| clock.rate) != Some(rate) {
            return Err(format!("the graph default rate did not confirm {rate} Hz"));
        }
        return Ok(());
    }
    // No sound server: the idle device write on the internal clock.
    backend
        .lock()
        .map_err(|_| "the device lock is poisoned".to_string())?
        .apply_audio(&serde_json::json!({ "sample_rate": rate }))
        .map(|_| ())
}

/// The active source rate, else the current graph rate.
fn source_or_graph_rate() -> u32 {
    pw_clock::playback_sources()
        .and_then(|list| pw_clock::select_playback_source(&list))
        .map(|source| source.rate)
        .or_else(|| pw_clock::read().map(|clock| clock.effective_rate()))
        .unwrap_or(0)
}

/// The current device, or why there is none.
fn device_answer(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    present: &AtomicBool,
    last_error: &Arc<Mutex<Option<String>>>,
) -> Value {
    if !present.load(Ordering::SeqCst) {
        return json!({"ok": false, "error": no_device_error(last_error)});
    }
    match backend.lock() {
        Ok(backend) => match backend.audio_snapshot() {
            Some(device) => json!({"ok": true, "device": device}),
            None => json!({"ok": false, "error": no_device_error(last_error)}),
        },
        Err(_) => json!({"ok": false, "error": "the device lock is poisoned"}),
    }
}

#[allow(clippy::too_many_arguments)]
/// Apply one audio-engine preference change (settings socket `engine`
/// op and the link settings plane share this path).
pub fn apply_engine_change(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &Arc<Mutex<TcsSettings>>,
    change: &Value,
) -> Result<(), String> {
    let mut state = match settings.lock() {
        Ok(state) => state,
        Err(_) => return Err("the settings lock is poisoned".into()),
    };
    if let Some(rate) = change.get("desired_rate") {
        let rate = rate.as_u64().map(|value| value as u32).filter(|value| *value > 0);
        state.set_desired_rate(rate);
        if let Some(rate) = rate {
            if let Err(error) = apply_desired_rate(backend, rate) {
                log::warn!("desired rate not confirmed: {error}");
            }
        }
    }
    // Quantum changes land only while idle. While a stream runs the
    // value is stored and applies at the next start; writing the graph
    // default or forcing a re-prepare mid-playback would renegotiate the
    // running graph.
    let stream_running = served_card_id(backend)
        .and_then(|card_id| pw_clock::card_stream(&card_id))
        .is_some();
    let mut quantum_to_apply = None;
    if let Some(quantum) = change.get("desired_quantum") {
        let quantum = quantum
            .as_u64()
            .map(|value| value as u32)
            .filter(|value| *value > 0);
        state.set_desired_quantum(quantum);
        if let Some(quantum) = quantum {
            if !stream_running {
                if let Err(error) = pw_clock::set_default_quantum(quantum) {
                    log::warn!("setting the graph default quantum failed: {error}");
                }
                quantum_to_apply = Some(quantum);
            }
        }
    }
    if let Some(enabled) = change.get("source_rate_lock").and_then(Value::as_bool) {
        state.set_source_rate_lock(enabled);
        if enabled && !stream_running {
            if let Some(safe) =
                ensure_safe_quantum(backend, &mut state, source_or_graph_rate(), false)
            {
                quantum_to_apply = Some(safe);
            }
        }
    }
    if let Err(error) = state.save() {
        log::warn!("tcs settings write failed: {error}");
    }
    drop(state);
    if let Some(quantum) = quantum_to_apply {
        let _ = apply_quantum_transfer(backend, quantum);
    }
    Ok(())
}


fn respond(
    line: &str,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    endpoint: &str,
    remote: &Arc<Mutex<RemoteSessions>>,
    on_switch: &SwitchFn,
    present: &AtomicBool,
    last_error: &Arc<Mutex<Option<String>>>,
    mismatch: &Arc<MismatchSlot>,
    settings: &Arc<Mutex<TcsSettings>>,
    sync_error: &Arc<Mutex<Option<String>>>,
    gui_error: &Arc<Mutex<Option<String>>>,
    writers: &crate::link::Writers,
) -> Value {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => return json!({"ok": false, "error": format!("bad request: {error}")}),
    };
    let op = request.get("op").and_then(Value::as_str);
    let pending = mismatch.current();
    // A switch opens a device and takes seconds; it must not run while the
    // backend lock is held, or the listener's requests would stall.
    let mut answer = if op == Some("mismatch") {
        let choice = request
            .get("choice")
            .or_else(|| request.get("answer"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match Answer::parse(choice) {
            Some(answer) => {
                // The answer names the question instance read above. The
                // slot refuses a stale generation, and the open transition
                // persists an accepted `always` policy only after applying
                // it, so a refused answer changes no policy.
                let generation = pending.as_ref().map(|pending| pending.generation);
                let accepted = generation
                    .map(|generation| mismatch.answer(answer, generation))
                    .transpose();
                match accepted {
                    Ok(Some(())) => json!({"ok": true}),
                    Ok(None) => json!({
                        "ok": false,
                        "error": "no startup mismatch is pending",
                    }),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            None => json!({
                "ok": false,
                "error": "choice must be totalcontrol, device or always",
            }),
        }
    } else if let Some(pending) = &pending {
        // The unit is held for comparison and is not advertised.  `get` must
        // still answer with the question; a write is refused until the
        // choice is applied.
        match op {
            Some("get") => json!({
                "ok": false,
                "error": "a startup mismatch is pending",
                "mismatch": pending.to_json(),
            }),
            Some("set") => json!({
                "ok": false,
                "error": "a startup mismatch is pending",
                "mismatch": pending.to_json(),
            }),
            Some("switch") => {
                let model = request.get("model").and_then(Value::as_str).unwrap_or("");
                let serial = request.get("serial").and_then(Value::as_str);
                match on_switch(model, serial) {
                    Ok(()) => device_answer(backend, present, last_error),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            _ => json!({"ok": false, "error": "unknown operation"}),
        }
    } else if matches!(op, Some("page_get") | Some("page_set")) {
        // The settings application's OSC, MIDI and startup pages.  The
        // page logic is shared with the link plane (`link.rs`); the
        // startup page names the served unit, so it needs one.
        let page = request.get("page").and_then(Value::as_str).unwrap_or("");
        if !matches!(page, "osc" | "midi" | "startup") {
            json!({"ok": false, "error": format!("unknown settings page {page}")})
        } else if page == "startup" && !present.load(Ordering::SeqCst) {
            json!({"ok": false, "error": "no unit is served"})
        } else if op == Some("page_get") {
            json!({
                "ok": true,
                "page": page,
                "value": crate::link::settings_page_data(
                    page, backend, settings, remote, endpoint, None,
                ),
            })
        } else {
            let change = request.get("change").cloned().unwrap_or(Value::Null);
            match crate::link::apply_settings_page(
                page, &change, backend, settings, remote, endpoint,
            ) {
                Ok(()) => json!({
                    "ok": true,
                    "page": page,
                    "value": crate::link::settings_page_data(
                        page, backend, settings, remote, endpoint, None,
                    ),
                }),
                Err(error) => json!({"ok": false, "error": error}),
            }
        }
    } else if op == Some("engine") {
        let change = request.get("change").cloned().unwrap_or(Value::Null);
        match apply_engine_change(backend, settings, &change) {
            Ok(()) => device_answer(backend, present, last_error),
            Err(error) => json!({"ok": false, "error": error}),
        }
    } else if op == Some("users") {
        let users = request.get("users").cloned().unwrap_or(Value::Null);
        let mut state = match settings.lock() {
            Ok(state) => state,
            Err(_) => return json!({"ok": false, "error": "the settings lock is poisoned"}),
        };
        if let Some(arr) = users.as_array() {
            match state.replace_users(arr) {
                Ok(()) => {
                    let _ = state.save();
                    let users = state.public_users();
                    drop(state);
                    crate::link::close_authenticated_sessions(writers);
                    json!({ "ok": true, "users": users })
                }
                Err(error) => json!({ "ok": false, "error": error }),
            }
        } else if users.is_null() {
            json!({ "ok": true, "users": state.public_users() })
        } else {
            json!({ "ok": false, "error": "users must be a list" })
        }
    } else if op == Some("switch") {
        let model = request.get("model").and_then(Value::as_str).unwrap_or("");
        let serial = request.get("serial").and_then(Value::as_str);
        match on_switch(model, serial) {
            Ok(()) => device_answer(backend, present, last_error),
            Err(error) => json!({"ok": false, "error": error}),
        }
    } else if !present.load(Ordering::SeqCst) && matches!(op, Some("get") | Some("set")) {
        json!({"ok": false, "error": no_device_error(last_error)})
    } else {
        let mut guard = match backend.lock() {
            Ok(guard) => guard,
            Err(_) => return json!({"ok": false, "error": "the device lock is poisoned"}),
        };
        match op {
            Some("get") => match guard.audio_snapshot() {
                Some(device) => json!({"ok": true, "device": device}),
                None => json!({"ok": false, "error": no_device_error(last_error)}),
            },
            Some("set") => {
                let change = request.get("change").cloned().unwrap_or(Value::Null);
                match guard.apply_audio(&change) {
                    Ok(device) => json!({"ok": true, "device": device}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            _ => json!({"ok": false, "error": "unknown operation"}),
        }
    };
    // The tray stops the daemon through the process that answers here.
    if let Value::Object(map) = &mut answer {
        map.insert("pid".into(), json!(std::process::id()));
        map.insert(
            "simulated".into(),
            json!(SIMULATED.load(Ordering::SeqCst)),
        );
        map.insert("remote".into(), remote_answer(endpoint, remote));
        if let Some(error) = sync_error.lock().ok().and_then(|error| error.clone()) {
            map.insert("sync_error".into(), json!(error));
        }
        if let Some(error) = gui_error.lock().ok().and_then(|error| error.clone()) {
            map.insert("gui_error".into(), json!(error));
        }
        if let Ok(state) = settings.lock() {
            map.insert(
                "engine".into(),
                json!({
                    "desired_rate": state.desired_rate(),
                    "desired_quantum": state.desired_quantum(),
                    "source_rate_lock": state.source_rate_lock(),
                }),
            );
        }
    }
    answer
}

/// The listener address and the clients with a live UDP session.
fn remote_answer(endpoint: &str, remote: &Arc<Mutex<RemoteSessions>>) -> Value {
    let clients = match remote.lock() {
        Ok(sessions) => sessions.client_ips(),
        Err(_) => Vec::new(),
    };
    json!({
        "endpoint": endpoint,
        "clients": clients
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::{claim_socket, respond, SwitchFn};
    use crate::backend::{Backend, BlobBackend};
    use crate::mismatch::{Answer, Slot as MismatchSlot};
    use crate::remote_session::{ClientKey, RemoteSessions};
    use crate::tcs_settings::{Settings as TcsSettings, StartupSync};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    fn test_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "totalcontrol-settings-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("test runtime directory");
        dir.join("settings.sock")
    }

    #[test]
    fn a_mock_owns_a_separate_settings_socket() {
        let (Some(real), Some(mock)) = (
            super::socket_path(false),
            super::socket_path(true),
        ) else {
            return;
        };
        assert!(real.ends_with("totalcontrol/settings.sock"), "{real:?}");
        assert!(
            mock.ends_with("totalcontrol/settings-mock.sock"),
            "{mock:?}"
        );
    }

    #[test]
    fn a_live_settings_socket_is_not_replaced() {
        let path = test_socket("live");
        let live = UnixListener::bind(&path).expect("bind live socket");
        assert!(claim_socket(&path).is_err(), "a live socket was replaced");
        assert!(
            UnixStream::connect(&path).is_ok(),
            "the live server lost its socket"
        );
        drop(live);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stale_settings_socket_is_reclaimed() {
        let path = test_socket("stale");
        {
            let _stale = UnixListener::bind(&path).expect("bind stale socket");
        }
        assert!(
            claim_socket(&path).is_ok(),
            "a stale socket was not reclaimed"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    const ENDPOINT: &str = "127.0.0.2:7010";

    fn remote() -> Arc<Mutex<RemoteSessions>> {
        Arc::new(Mutex::new(RemoteSessions::new()))
    }

    fn backend() -> Arc<Mutex<Box<dyn Backend>>> {
        Arc::new(Mutex::new(Box::new(BlobBackend::empty())))
    }

    fn present() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(true))
    }

    fn last_error() -> Arc<Mutex<Option<String>>> {
        Arc::new(Mutex::new(None))
    }

    fn mismatch() -> Arc<MismatchSlot> {
        Arc::new(MismatchSlot::new())
    }

    fn tcs_settings() -> Arc<Mutex<TcsSettings>> {
        Arc::new(Mutex::new(TcsSettings::default()))
    }

    fn sync_error() -> Arc<Mutex<Option<String>>> {
        Arc::new(Mutex::new(None))
    }

    fn recorder() -> (SwitchFn, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let switch: SwitchFn = Arc::new(move |model: &str, _serial: Option<&str>| {
            seen.lock().unwrap().push(model.to_string());
            Ok(())
        });
        (switch, calls)
    }

    /// The switch names the model it wants and answers with the process id,
    /// so the tray can stop the daemon through the reply.
    #[test]
    fn a_switch_asks_for_the_model_and_reports_the_process() {
        let (switch, calls) = recorder();
        let answer = respond(
            r#"{"op":"switch","model":"uc"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &present(),
            &last_error(),
            &mismatch(),
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(*calls.lock().unwrap(), vec!["uc".to_string()]);
        assert_eq!(answer["pid"], serde_json::json!(std::process::id()));
        // A blob backend has no device to describe, but the switch call ran.
        assert_eq!(answer["ok"], serde_json::json!(false));
    }

    /// A refused switch keeps the daemon serving the previous unit and
    /// reports why.
    #[test]
    fn a_refused_switch_reports_the_reason() {
        let switch: SwitchFn =
            Arc::new(|_, _| Err("cannot open fireface: no unit".into()));
        let answer = respond(
            r#"{"op":"switch","model":"ucx"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &present(),
            &last_error(),
            &mismatch(),
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
        assert_eq!(
            answer["error"],
            serde_json::json!("cannot open fireface: no unit")
        );
        assert!(answer["pid"].is_number());
    }

    #[test]
    fn a_waiting_daemon_reports_no_device() {
        let (switch, _) = recorder();
        let answer = respond(
            r#"{"op":"get"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &Arc::new(AtomicBool::new(false)),
            &last_error(),
            &mismatch(),
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
        assert_eq!(
            answer["error"],
            serde_json::json!("this server has no device")
        );
    }

    /// The tray shows the Remote endpoint and one entry per connected client.
    #[test]
    fn the_answer_carries_the_endpoint_and_the_live_clients() {
        let (switch, _) = recorder();
        let remote = remote();
        remote.lock().unwrap().register_udp(ClientKey {
            ip: "127.0.0.1".parse().unwrap(),
            nonce: 4,
        });
        let answer = respond(
            r#"{"op":"get"}"#,
            &backend(),
            ENDPOINT,
            &remote,
            &switch,
            &present(),
            &last_error(),
            &mismatch(),
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["remote"]["endpoint"], serde_json::json!(ENDPOINT));
        assert_eq!(
            answer["remote"]["clients"],
            serde_json::json!(["127.0.0.1"])
        );
    }

    #[test]
    fn a_pending_mismatch_is_readable_and_answerable_while_the_open_waits() {
        use crate::mismatch::{Group, Item, Pending};
        let slot = mismatch();
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "key".into(),
            vec![Item {
                group: Group::ChannelFx,
                text: "AN1 gain: device 0, TotalControl 12".into(),
            }],
        ));
        let (switch, _) = recorder();
        let answer = respond(
            r#"{"op":"get"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &Arc::new(AtomicBool::new(false)),
            &last_error(),
            &slot,
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
        assert_eq!(answer["mismatch"]["model"], "Fireface UCX");
        assert_eq!(
            answer["mismatch"]["groups"][0]["items"][0],
            "AN1 gain: device 0, TotalControl 12"
        );

        let answer = respond(
            r#"{"op":"mismatch","choice":"device"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &Arc::new(AtomicBool::new(false)),
            &last_error(),
            &slot,
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(true));
        assert_eq!(
            slot.wait_answer(std::time::Duration::from_millis(1)),
            Some(Answer::Device)
        );
    }

    /// The answer path saves TCS settings.  Point `XDG_CONFIG_HOME` at a
    /// temporary directory so the test never touches a user's file.
    struct TempConfig {
        _guard: std::sync::MutexGuard<'static, ()>,
        old: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl TempConfig {
        fn new(name: &str) -> Self {
            static ENV: Mutex<()> = Mutex::new(());
            let guard = ENV.lock().unwrap_or_else(|error| error.into_inner());
            let old = std::env::var_os("XDG_CONFIG_HOME");
            let dir = std::env::temp_dir().join(format!(
                "totalcontrol-settings-config-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_var("XDG_CONFIG_HOME", &dir);
            Self {
                _guard: guard,
                old,
                dir,
            }
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            match &self.old {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_settings_answer_is_accepted_without_storing_the_policy() {
        // The settings socket only delivers the answer. The open
        // transition persists an accepted `always` policy when it applies
        // the answer, so a refused or superseded answer stores nothing.
        let _config = TempConfig::new("always");
        use crate::mismatch::{Pending};
        let slot = mismatch();
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "Fireface-UCX-unit".into(),
            Vec::new(),
        ));
        let settings = tcs_settings();
        let (switch, _) = recorder();
        let answer = respond(
            r#"{"op":"mismatch","choice":"always"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &Arc::new(AtomicBool::new(false)),
            &last_error(),
            &slot,
            &settings,
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(true));
        assert_eq!(
            slot.wait_answer(std::time::Duration::from_millis(1)),
            Some(crate::mismatch::Answer::AlwaysTotalControl)
        );
        assert_eq!(
            settings.lock().unwrap().policy("Fireface-UCX-unit"),
            StartupSync::Ask
        );
    }

    #[test]
    fn an_unknown_operation_is_refused() {
        let (switch, _) = recorder();
        let answer = respond(
            r#"{"op":"dance"}"#,
            &backend(),
            ENDPOINT,
            &remote(),
            &switch,
            &present(),
            &last_error(),
            &mismatch(),
            &tcs_settings(),
            &sync_error(),
            &sync_error(),
            &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
    }

    #[test]
    fn allowed_rates_restore_only_while_the_list_is_still_ours() {
        let device = [44_100, 48_000, 96_000];
        let stock = [48_000];
        // A differing live list is written to the device list.
        assert_eq!(
            super::allowed_rates_to_write(&stock, None, &device),
            Some(device.to_vec())
        );
        // The live list already equal to the device list needs no write.
        assert_eq!(super::allowed_rates_to_write(&device, None, &device), None);
        // Restore: only while the live list is still the one TCS wrote.
        assert_eq!(
            super::allowed_rates_to_restore(Some(&device), Some(&device), Some(&stock)),
            Some(stock.to_vec())
        );
        // Another writer changed the list after TCS: never overwrite it.
        assert_eq!(
            super::allowed_rates_to_restore(Some(&stock), Some(&device), Some(&stock)),
            None
        );
        // Nothing saved (the packaged list already matched): no restore.
        assert_eq!(
            super::allowed_rates_to_restore(Some(&device), Some(&device), None),
            None
        );
        // PipeWire absent: no restore.
        assert_eq!(
            super::allowed_rates_to_restore(None, Some(&device), Some(&stock)),
            None
        );
    }

    fn caps_if5() -> totalcontrol_core::audio_path::RateCaps {
        // UCX interrupt envelope: period floor one URB per rate band.
        totalcontrol_core::audio_path::RateCaps::new(
            totalcontrol_core::pw_clock::DEVICE_SAMPLE_RATES.to_vec(),
            vec![
                (32_000, 16),
                (44_100, 16),
                (48_000, 16),
                (64_000, 32),
                (88_200, 32),
                (96_000, 32),
                (128_000, 64),
                (176_400, 64),
                (192_000, 64),
            ],
            16,
        )
    }

    #[test]
    fn policy_period_prefers_the_running_period() {
        let caps = caps_if5();
        // A running PCM at 1024 pins 1024 whatever the stored desired is:
        // pinning the stored 48 would collapse the period at the next
        // re-prepare between tracks.
        assert_eq!(
            super::policy_period(&caps, 48_000, Some(1024), Some(48)),
            1024
        );
        assert_eq!(
            super::policy_period(&caps, 96_000, Some(1024), Some(512)),
            1024
        );
    }

    #[test]
    fn policy_period_sanitizes_the_stored_desired_while_idle() {
        let caps = caps_if5();
        // Idle: the stored value raised to the pitch-safe minimum at the
        // rate (96 at 44.1 kHz, 384 at 192 kHz), rounded up to a whole-URB
        // multiple at every rate (96 is not a multiple of the 64-frame URB
        // at 192 kHz, so the pin becomes 128).
        assert_eq!(super::policy_period(&caps, 44_100, None, Some(48)), 128);
        assert_eq!(super::policy_period(&caps, 48_000, None, Some(96)), 128);
        assert_eq!(
            super::policy_period(&caps, 192_000, None, Some(48)),
            384
        );
        // A stored value at or above the floor is kept as chosen.
        assert_eq!(
            super::policy_period(&caps, 48_000, None, Some(512)),
            512
        );
        // Nothing stored and nothing running: no pin.
        assert_eq!(super::policy_period(&caps, 48_000, None, None), 0);
        assert_eq!(super::policy_period(&caps, 0, None, Some(512)), 0);
        // A zero running period is not a pin.
        assert_eq!(
            super::policy_period(&caps, 48_000, Some(0), Some(512)),
            512
        );
    }
}
