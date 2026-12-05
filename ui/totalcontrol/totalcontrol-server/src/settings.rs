//! The daemon's interim settings endpoint.
//!
//! TotalDaemon owns the device, so the settings dialogs ask the daemon for
//! the device facts and audio settings instead of opening the unit a second
//! time.  This endpoint exposes the settings the daemon can already read and
//! write; the shared TotalDaemon settings model replaces it.  It is a Unix
//! socket carrying one JSON request and one JSON response per line:
//!
//! ```text
//! {"op":"get"}                      -> {"ok":true,"device":{...}}
//! {"op":"set","change":{...}}       -> {"ok":true,"device":{...}}
//! {"op":"switch","model":"uc"}      -> {"ok":true,"device":{...}}
//! ```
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
use crate::remote_session::RemoteSessions;

/// `$XDG_RUNTIME_DIR/totalcontrol/settings.sock`, next to the other
/// per-session TotalControl files.
pub fn socket_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(base.join("totalcontrol").join("settings.sock"))
}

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
pub fn serve(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    endpoint: String,
    remote: Arc<Mutex<RemoteSessions>>,
    on_switch: SwitchFn,
    present: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    let Some(path) = socket_path() else {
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
        .name("totaldaemon-settings".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(
                    stream,
                    &backend,
                    &endpoint,
                    &remote,
                    &on_switch,
                    &present,
                    &last_error,
                );
            }
        })
        .ok();
}

/// One request line, one response line.
fn answer(
    stream: UnixStream,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    endpoint: &str,
    remote: &Arc<Mutex<RemoteSessions>>,
    on_switch: &SwitchFn,
    present: &Arc<AtomicBool>,
    last_error: &Arc<Mutex<Option<String>>>,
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
        .unwrap_or_else(|| "this daemon has no device".to_string())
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

fn respond(
    line: &str,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    endpoint: &str,
    remote: &Arc<Mutex<RemoteSessions>>,
    on_switch: &SwitchFn,
    present: &AtomicBool,
    last_error: &Arc<Mutex<Option<String>>>,
) -> Value {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => return json!({"ok": false, "error": format!("bad request: {error}")}),
    };
    let op = request.get("op").and_then(Value::as_str);
    // A switch opens a device and takes seconds; it must not run while the
    // backend lock is held, or the listener's requests would stall.
    let mut answer = if op == Some("switch") {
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
        map.insert("remote".into(), remote_answer(endpoint, remote));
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
    use crate::remote_session::{ClientKey, RemoteSessions};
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
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
        assert_eq!(
            answer["error"],
            serde_json::json!("this daemon has no device")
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
        );
        assert_eq!(answer["remote"]["endpoint"], serde_json::json!(ENDPOINT));
        assert_eq!(
            answer["remote"]["clients"],
            serde_json::json!(["127.0.0.1"])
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
        );
        assert_eq!(answer["ok"], serde_json::json!(false));
    }
}
