//! The daemon's settings client.
//!
//! TotalDaemon owns the device, so the audio dialog asks the daemon for the
//! device facts and writes changes through it.  One JSON request and one
//! JSON response per line on the user's runtime socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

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
    pub width: f32,
    pub an12: bool,
    pub input_link: bool,
    pub eq_for_record: bool,
    pub optical_out_spdif: bool,
    pub caps: Caps,
}

#[derive(Deserialize)]
struct Response {
    ok: bool,
    #[serde(default)]
    device: Option<AudioSnapshot>,
    #[serde(default)]
    error: Option<String>,
}

fn request(line: &str) -> Result<AudioSnapshot, String> {
    let path = socket_path().ok_or_else(|| "no runtime directory".to_string())?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|_| "TotalDaemon is not running".to_string())?;
    let timeout = Some(Duration::from_secs(2));
    stream
        .set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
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
            .unwrap_or_else(|| "the daemon refused the request".into()));
    }
    response
        .device
        .ok_or_else(|| "the daemon returned no device".to_string())
}

/// Read the current device facts and audio settings.
pub fn get() -> Result<AudioSnapshot, String> {
    request(r#"{"op":"get"}"#)
}

/// Apply one change and receive the refreshed snapshot.
pub fn set(change: &Value) -> Result<AudioSnapshot, String> {
    let line = serde_json::json!({"op": "set", "change": change}).to_string();
    request(&line)
}
