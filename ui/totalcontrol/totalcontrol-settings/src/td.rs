//! The daemon's settings client.
//!
//! TotalControl owns the device, so the audio dialog asks the daemon for the
//! device facts and writes changes through it.  One JSON request and one
//! JSON response per line on the user's runtime socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `$XDG_RUNTIME_DIR/totalcontrol/settings.sock`, written by the daemon.
fn socket_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(base.join("totalcontrol").join("settings.sock"))
}

/// Which device-owned rows the unit has a register for.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Caps {
    pub protocol_features: bool,
    pub pitch: bool,
    pub width: bool,
    pub an12: bool,
    pub input_link: bool,
    pub eq_for_record: bool,
    pub optical_out: bool,
    #[serde(default)]
    pub word_clock_termination: bool,
}

/// One digital input's lock state.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct InputSync {
    pub input: String,
    pub lock: bool,
    #[serde(default)]
    pub sync: bool,
    #[serde(default)]
    pub rate: Option<u32>,
}

/// The device facts and audio settings one dialog shows.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AudioSnapshot {
    pub model: String,
    pub serial: Option<String>,
    pub firmware: Option<u32>,
    /// The transport/personality short label (`IF0`, `IF5`, `PC`, `AP`).
    #[serde(default)]
    pub personality: Option<String>,
    pub card_id: Option<String>,
    pub clock_source: String,
    pub clock_sources: Vec<String>,
    pub sample_rate: u32,
    #[serde(default)]
    pub current_rate: Option<u32>,
    pub sample_rates: Vec<u32>,
    #[serde(default)]
    pub word_clock_termination: bool,
    #[serde(default)]
    pub word_clock_single_speed: bool,
    #[serde(default)]
    pub spdif_professional: bool,
    #[serde(default)]
    pub input_sync: Vec<InputSync>,
    pub pitch_percent: f32,
    #[serde(default)]
    pub line_in_ref: Option<u16>,
    /// Shared reference for inputs 5-8.  The UC exposes it as
    /// `line_in_ref`; the UCX as `line_in_ref_58`.
    #[serde(default)]
    pub line_in_ref_58: Option<u16>,
    #[serde(default)]
    pub line_out_ref: Option<u16>,
    #[serde(default)]
    pub phones_ref: Option<u16>,
    pub width: f32,
    pub an12: bool,
    pub input_link: bool,
    pub eq_for_record: bool,
    pub optical_out_spdif: bool,
    /// Driver transport counters and watermarks, when the daemon exposes
    /// them.  The shape is the hwdep diagnostics object.
    #[serde(default)]
    pub diagnostics: Option<serde_json::Value>,
    pub caps: Caps,
    /// The TCS installation preference for the idle/default rate.
    #[serde(default)]
    pub desired_rate: Option<u32>,
    /// The TCS installation preference for the quantum or period.
    #[serde(default)]
    pub desired_quantum: Option<u32>,
    /// Force the graph rate to the active playback source's rate.
    #[serde(default)]
    pub source_rate_lock: bool,
}

/// The engine preferences TCS reports with every device answer.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EngineSettings {
    #[serde(default)]
    pub desired_rate: Option<u32>,
    #[serde(default)]
    pub desired_quantum: Option<u32>,
    #[serde(default)]
    pub source_rate_lock: bool,
}

/// The Remote listener the daemon reports.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RemoteInfo {
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub clients: Vec<String>,
}

/// One group of startup-mismatch differences.
#[derive(Debug, Clone, Deserialize)]
pub struct MismatchGroup {
    pub label: String,
    pub items: Vec<String>,
}

/// The pending startup mismatch question, as TCS publishes it.
#[derive(Debug, Clone, Deserialize)]
pub struct MismatchPending {
    pub model: String,
    #[serde(default)]
    pub groups: Vec<MismatchGroup>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub applying: bool,
}

#[derive(Deserialize)]
struct Response {
    ok: bool,
    #[serde(default)]
    device: Option<AudioSnapshot>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    remote: Option<RemoteInfo>,
    #[serde(default)]
    engine: Option<EngineSettings>,
    #[serde(default)]
    mismatch: Option<MismatchPending>,
    #[serde(default)]
    users: Option<Vec<Value>>,
    #[serde(default)]
    value: Option<Value>,
}

fn request_response(line: &str) -> Result<Response, String> {
    let path = socket_path().ok_or_else(|| "no runtime directory".to_string())?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|_| "TotalControl is not running".to_string())?;
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    BufReader::new(&stream)
        .read_line(&mut response)
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&response).map_err(|error| error.to_string())
}

fn request(line: &str) -> Result<AudioSnapshot, String> {
    let response = request_response(line)?;
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "the daemon refused the request".into()));
    }
    let mut device = response
        .device
        .ok_or_else(|| "the daemon returned no device".to_string())?;
    if let Some(engine) = response.engine {
        device.desired_rate = engine.desired_rate;
        device.desired_quantum = engine.desired_quantum;
        device.source_rate_lock = engine.source_rate_lock;
    }
    Ok(device)
}

/// Set the TCS engine preference. TCS applies it as a non-forcing default.
pub fn set_engine(change: Value) -> Result<AudioSnapshot, String> {
    let line = serde_json::json!({"op": "engine", "change": change}).to_string();
    request(&line)
}

/// Set the desired quantum or period.
pub fn set_desired_quantum(quantum: u32) -> Result<AudioSnapshot, String> {
    set_engine(serde_json::json!({"desired_quantum": quantum}))
}

/// Set the device pitch in percent. Used by the live slider apply during a
/// drag; the release commit uses the same write.
pub fn set_pitch(pitch: f32) -> Result<AudioSnapshot, String> {
    set(&serde_json::json!({ "pitch_percent": pitch }))
}

/// Set the desired idle/default rate.
pub fn set_desired_rate(rate: u32) -> Result<AudioSnapshot, String> {
    set_engine(serde_json::json!({"desired_rate": rate}))
}

/// Turn the source-rate lock on or off.
pub fn set_source_rate_lock(enabled: bool) -> Result<AudioSnapshot, String> {
    set_engine(serde_json::json!({"source_rate_lock": enabled}))
}

/// The Remote listener, also when the daemon has no device; `None` when no
/// daemon answers.
pub fn remote() -> Option<RemoteInfo> {
    request_response(r#"{"op":"get"}"#)
        .ok()
        .and_then(|response| response.remote)
}

/// Read the current device facts and audio settings.
pub fn get() -> Result<AudioSnapshot, String> {
    request(r#"{"op":"get"}"#)
}

/// The pending startup mismatch, if TCS is waiting for an answer.
pub fn mismatch() -> Result<Option<MismatchPending>, String> {
    Ok(request_response(r#"{"op":"get"}"#)?.mismatch)
}

/// Answer the pending startup mismatch: `device`, `totalcontrol` or
/// `always`.
pub fn answer_mismatch(choice: &str) -> Result<(), String> {
    let line = serde_json::json!({ "op": "mismatch", "choice": choice }).to_string();
    let response = request_response(&line)?;
    if response.ok {
        Ok(())
    } else {
        Err(response
            .error
            .unwrap_or_else(|| "the daemon refused the answer".into()))
    }
}

/// The public user list (name and rights, never secrets).
pub fn users() -> Result<Vec<Value>, String> {
    let response = request_response(r#"{"op":"users"}"#)?;
    if response.ok {
        Ok(response.users.unwrap_or_default())
    } else {
        Err(response.error.unwrap_or_else(|| "the daemon refused".into()))
    }
}

/// Replace the user list.  Entries may carry a plaintext `token` for
/// new or changed credentials; the daemon stores only hashes.
pub fn set_users(users: &[Value]) -> Result<Vec<Value>, String> {
    let line = serde_json::json!({ "op": "users", "users": users }).to_string();
    let response = request_response(&line)?;
    if response.ok {
        Ok(response.users.unwrap_or_default())
    } else {
        Err(response.error.unwrap_or_else(|| "the daemon refused".into()))
    }
}

/// Read one TCS settings page (`osc`, `midi` or `startup`).
pub fn page_get(page: &str) -> Result<Value, String> {
    let line = serde_json::json!({ "op": "page_get", "page": page }).to_string();
    let response = request_response(&line)?;
    if response.ok {
        response
            .value
            .ok_or_else(|| "the daemon returned no page".to_string())
    } else {
        Err(response
            .error
            .unwrap_or_else(|| "the daemon refused the request".into()))
    }
}

/// Write one TCS settings page and receive the refreshed page.
pub fn page_set(page: &str, change: &Value) -> Result<Value, String> {
    let line = serde_json::json!({ "op": "page_set", "page": page, "change": change }).to_string();
    let response = request_response(&line)?;
    if response.ok {
        response
            .value
            .ok_or_else(|| "the daemon returned no page".to_string())
    } else {
        Err(response
            .error
            .unwrap_or_else(|| "the daemon refused the change".into()))
    }
}

/// Apply one change and receive the refreshed snapshot.
pub fn set(change: &Value) -> Result<AudioSnapshot, String> {
    let line = serde_json::json!({"op": "set", "change": change}).to_string();
    request(&line)
}
