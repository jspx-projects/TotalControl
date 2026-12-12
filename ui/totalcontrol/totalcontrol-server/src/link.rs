//! Native GUI link listener (CLIENT-SPEC).
//!
//! Slice 1 is read-only: handshake, snapshot, deltas from blob diffs,
//! and meter frames.  Writes are refused until the write path lands;
//! slice 2 replaces blob-diff deltas with the change journal so that
//! origin withholding and per-transition revisions hold.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use totalcontrol_link::frame::*;
use totalcontrol_link::payload::*;
use totalcontrol_link::record::{decode_records, Key, Record, SEQUENCE_KEY, SESSION_ID_KEY};

use crate::backend::Backend;
use crate::meter;

pub fn socket_path(simulated: bool) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let name = if simulated { "link-mock.sock" } else { "link.sock" };
    Some(base.join("totalcontrol").join(name))
}

fn claim_socket(path: &PathBuf) -> std::io::Result<UnixListener> {
    match UnixStream::connect(path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another link server owns this socket",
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(path));
        let _ = std::fs::set_permissions(
            path.parent().unwrap_or(path),
            std::fs::Permissions::from_mode(0o700),
        );
    }
    UnixListener::bind(path)
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// Serve link sessions for the whole server run.
pub fn serve(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    epoch: Arc<AtomicU64>,
    simulated: bool,
) {
    let Some(path) = socket_path(simulated) else {
        eprintln!("link: no XDG_RUNTIME_DIR, GUI clients cannot connect");
        return;
    };
    let listener = match claim_socket(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("link: cannot bind {}: {e}", path.display());
            return;
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let backend = Arc::clone(&backend);
        let epoch = Arc::clone(&epoch);
        std::thread::spawn(move || {
            let _ = session(stream, backend, epoch);
        });
    }
}

type Shared = [u8; 4];

fn blob_state(backend: &Arc<Mutex<Box<dyn Backend>>>) -> (Vec<Record>, BTreeMap<Key, Shared>, u64) {
    let guard = backend.lock().unwrap();
    let blob = guard.blob();
    let records = decode_records(&blob);
    let mut map = BTreeMap::new();
    let mut revision = 0u64;
    for (key, value) in &records {
        if *key == SEQUENCE_KEY {
            revision = totalcontrol_link::record::value_f32(value) as u64;
        }
        if *key == SESSION_ID_KEY || *key == SEQUENCE_KEY {
            continue;
        }
        map.insert(*key, *value);
    }
    (records, map, revision)
}

fn snapshot_records(records: &[Record]) -> Vec<Record> {
    records
        .iter()
        .filter(|(k, _)| *k != SESSION_ID_KEY && *k != SEQUENCE_KEY)
        .copied()
        .collect()
}

fn send_snapshot<W: Write>(
    w: &mut W,
    epoch: u64,
    revision: u64,
    records: &[Record],
    seq: &mut u32,
) -> Result<(), FrameError> {
    // Chunk by encoded payload size.
    let mut chunk: Vec<Record> = Vec::new();
    let mut at = 0usize;
    let flush = |w: &mut W, chunk: &[Record], more: bool, seq: &mut u32| -> Result<(), FrameError> {
        let payload = encode_snapshot_chunk(epoch, revision, chunk);
        let frame = Frame {
            kind: KIND_SNAPSHOT,
            flags: if more { FLAG_MORE } else { 0 },
            seq: *seq,
            payload,
        };
        *seq += 1;
        write_frame(w, &frame)
    };
    for record in records {
        if !chunk.is_empty() && 16 + (chunk.len() + 1) * 8 > MAX_SNAPSHOT_PAYLOAD {
            flush(w, &chunk, true, seq)?;
            chunk.clear();
        }
        chunk.push(*record);
        at += 1;
        let _ = at;
    }
    flush(w, &chunk, false, seq)
}

fn device_identity(backend: &Arc<Mutex<Box<dyn Backend>>>) -> (DeviceIdentity, serde_json::Value) {
    let guard = backend.lock().unwrap();
    match guard.audio_snapshot() {
        Some(snap) => {
            let text = |k: &str| {
                snap.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string()
            };
            (
                DeviceIdentity { model: text("model"), serial: text("serial") },
                snap.get("caps").cloned().unwrap_or(serde_json::json!({})),
            )
        }
        None => (DeviceIdentity { model: String::new(), serial: String::new() }, serde_json::json!({})),
    }
}

fn session(
    mut stream: UnixStream,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    epoch: Arc<AtomicU64>,
) -> Result<(), String> {
    let hello_frame = read_frame(&mut stream).map_err(|e| e.to_string())?;
    if hello_frame.kind != KIND_HELLO {
        return Err("link: first frame is not Hello".into());
    }
    let hello: Hello = serde_json::from_slice(&hello_frame.payload)
        .map_err(|e| format!("link: bad Hello: {e}"))?;
    if hello.version_major != VERSION_MAJOR {
        let _ = write_frame(
            &mut stream,
            &Frame {
                kind: KIND_ERROR,
                flags: 0,
                seq: 0,
                payload: format!("unsupported protocol major {}", hello.version_major).into_bytes(),
            },
        );
        return Err("link: version refused".into());
    }
    let session_id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    let my_epoch = epoch.load(Ordering::SeqCst);
    let (records, mut last_map, mut last_rev) = blob_state(&backend);
    let (device, capabilities) = device_identity(&backend);
    let present_units = if device.model.is_empty() { Vec::new() } else { vec![device.clone()] };
    let ack = HelloAck {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        session_id,
        epoch: my_epoch,
        revision: last_rev,
        device,
        present_units,
        capabilities,
        user_name: "local".into(),
        rights: "full".into(),
        scope_pairs: Vec::new(),
        users: Vec::new(),
    };
    write_frame(
        &mut stream,
        &Frame {
            kind: KIND_HELLO_ACK,
            flags: 0,
            seq: 1,
            payload: serde_json::to_vec(&ack).map_err(|e| e.to_string())?,
        },
    )
    .map_err(|e| e.to_string())?;
    let mut seq: u32 = 2;
    send_snapshot(&mut stream, my_epoch, last_rev, &snapshot_records(&records), &mut seq)
        .map_err(|e| e.to_string())?;

    // Reader thread forwards client frames to the session loop.
    let reader = stream.try_clone().map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel::<Frame>();
    std::thread::spawn(move || {
        let mut r = reader;
        loop {
            match read_frame(&mut r) {
                Ok(f) => {
                    if tx.send(f).is_err() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });

    let meter_hz = hello.meter_hz.clamp(1, 60).max(1);
    let meter_period = Duration::from_millis((1000 / meter_hz as u64).max(1));
    let mut meter_seq: u64 = 0;
    let mut last_meter = std::time::Instant::now() - meter_period;
    let alive = Arc::new(AtomicBool::new(true));

    loop {
        // Client frames (non-blocking drain between ticks).
        loop {
            match rx.try_recv() {
                Ok(frame) => {
                    seq = handle_client_frame(&mut stream, frame, &backend, my_epoch, &mut last_map, &mut last_rev, seq)?;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if epoch.load(Ordering::SeqCst) != my_epoch {
            let event = Event { kind: "epoch_close".into(), detail: serde_json::json!({}) };
            let _ = write_frame(
                &mut stream,
                &Frame {
                    kind: KIND_EVENT,
                    flags: 0,
                    seq,
                    payload: serde_json::to_vec(&event).unwrap_or_default(),
                },
            );
            return Ok(());
        }
        // Delta poll.
        let (records, map, revision) = blob_state(&backend);
        if revision != last_rev || map != last_map {
            let changed: Vec<Record> = map
                .iter()
                .filter(|(k, v)| last_map.get(*k) != Some(*v))
                .map(|(k, v)| (*k, *v))
                .collect();
            if !changed.is_empty() || revision != last_rev {
                let payload = encode_delta(my_epoch, last_rev, revision, 0, &changed);
                write_frame(&mut stream, &Frame { kind: KIND_DELTA, flags: 0, seq, payload })
                    .map_err(|e| e.to_string())?;
                seq += 1;
            }
            last_map = map;
            last_rev = revision;
            let _ = records;
        }
        // Meter tick.
        if last_meter.elapsed() >= meter_period {
            last_meter = std::time::Instant::now();
            let words = backend.lock().unwrap().meters();
            let mut channels = Vec::with_capacity(56);
            for word in words.iter() {
                channels.push(MeterChannel {
                    rms_db: meter::rms_db(*word),
                    peak_db: meter::peak_db(*word),
                    over: meter::over(*word),
                });
            }
            // Two FX buses follow the 54 directed channels; slice 1 sends
            // silence for them (no FX words in the meter bank).
            channels.truncate(54);
            channels.push(MeterChannel::default());
            channels.push(MeterChannel::default());
            meter_seq += 1;
            let frame = MeterFrame { epoch: my_epoch, seq: meter_seq, channels };
            write_frame(
                &mut stream,
                &Frame { kind: KIND_METERS, flags: 0, seq, payload: frame.encode() },
            )
            .map_err(|e| e.to_string())?;
            seq += 1;
        }
        if !alive.load(Ordering::Relaxed) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_client_frame<W: Write>(
    w: &mut W,
    frame: Frame,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    my_epoch: u64,
    last_map: &mut BTreeMap<Key, Shared>,
    last_rev: &mut u64,
    mut seq: u32,
) -> Result<u32, String> {
    match frame.kind {
        KIND_PING => {
            write_frame(w, &Frame { kind: KIND_PONG, flags: 0, seq, payload: frame.payload })
                .map_err(|e| e.to_string())?;
            seq += 1;
        }
        KIND_RESYNC => {
            let (records, map, revision) = blob_state(backend);
            send_snapshot(w, my_epoch, revision, &snapshot_records(&records), &mut seq)
                .map_err(|e| e.to_string())?;
            *last_map = map;
            *last_rev = revision;
        }
        KIND_SET | KIND_SET_BATCH | KIND_ACTION => {
            // Read-only in slice 1.  Every request still gets its Ack.
            let request_id = if frame.payload.len() >= 8 {
                u64::from_le_bytes(frame.payload[..8].try_into().unwrap_or([0u8; 8]))
            } else {
                0
            };
            let ack = Ack {
                request_id,
                outcome: AckOutcome::Refused,
                revision: *last_rev,
                reason: Some("unavailable control".into()),
                applied: None,
                failed: None,
            };
            write_frame(
                w,
                &Frame {
                    kind: KIND_ACK,
                    flags: 0,
                    seq,
                    payload: serde_json::to_vec(&ack).map_err(|e| e.to_string())?,
                },
            )
            .map_err(|e| e.to_string())?;
            seq += 1;
        }
        _ => {}
    }
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BlobBackend;
    use totalcontrol_link::client::{ClientEvent, Session};
    use totalcontrol_link::record::f32_value;

    #[test]
    fn client_receives_snapshot_delta_and_meters() {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        // Seed one record through the backend.
        {
            let mut guard = backend.lock().unwrap();
            guard.apply(&[([0x02, 0x00, 0x10, 0x80], f32_value(1.0))]);
        }
        let epoch = Arc::new(AtomicU64::new(1));
        let dir = std::env::temp_dir().join(format!("tc-link-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("link.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let b2 = Arc::clone(&backend);
        let e2 = Arc::clone(&epoch);
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let _ = session(stream, b2, e2);
            }
        });
        let hello = Hello::new("test-instance".into());
        let session = Session::connect_unix(&path, hello).unwrap();
        let mut saw_snapshot = false;
        let mut saw_meters = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match session.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ClientEvent::Snapshot { records, .. }) => {
                    saw_snapshot = records.iter().any(|(k, _)| *k == [0x02, 0x00, 0x10, 0x80]);
                }
                Ok(ClientEvent::Meters(_)) => saw_meters = true,
                Ok(ClientEvent::Closed(e)) => panic!("link closed early: {e}"),
                Ok(_) => {}
                Err(_) => {
                    if saw_snapshot && saw_meters {
                        break;
                    }
                }
            }
            if saw_snapshot && saw_meters {
                break;
            }
        }
        assert!(saw_snapshot, "snapshot carried the seeded record");
        assert!(saw_meters, "meter frames arrived");
        // A backend change becomes a delta.
        {
            let mut guard = backend.lock().unwrap();
            guard.apply(&[([0x02, 0x00, 0x10, 0x80], f32_value(0.0))]);
        }
        let mut saw_delta = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !saw_delta {
            if let Ok(ClientEvent::Delta { records, .. }) =
                session.events.recv_timeout(Duration::from_millis(200))
            {
                saw_delta = records.iter().any(|(k, v)| *k == [0x02, 0x00, 0x10, 0x80] && *v == f32_value(0.0));
            }
        }
        assert!(saw_delta, "delta carried the change");
        session.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
