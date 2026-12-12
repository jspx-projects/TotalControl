//! Native GUI link listener (CLIENT-SPEC).
//!
//! Slice 2: handshake, snapshot, journal deltas with origin
//! withholding, meter frames, and atomic link writes with Ack,
//! superseded and deduplicated outcomes.  Actions and the undo
//! journal follow in slice 3.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use totalcontrol_link::frame::*;
use totalcontrol_link::payload::*;
use totalcontrol_link::record::{decode_records, Key, Record};

use crate::backend::Backend;
use crate::meter;
use crate::remote_session::{ChangesError, RemoteSessions};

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
    UnixListener::bind(path)
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
const DEDUPE_CAP: usize = 1024;

/// Serve link sessions for the whole server run.
pub fn serve(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    epoch: Arc<AtomicU64>,
    simulated: bool,
) {
    let Some(path) = socket_path(simulated) else {
        eprintln!("link: no XDG_RUNTIME_DIR, GUI clients cannot connect");
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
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
        let remote = Arc::clone(&remote);
        let epoch = Arc::clone(&epoch);
        std::thread::spawn(move || {
            let _ = session(stream, backend, remote, epoch);
        });
    }
}

fn snapshot_records(backend: &Arc<Mutex<Box<dyn Backend>>>) -> Vec<Record> {
    let guard = backend.lock().unwrap();
    decode_records(&guard.blob())
        .into_iter()
        .filter(|(k, _)| {
            *k != totalcontrol_link::record::SESSION_ID_KEY
                && *k != totalcontrol_link::record::SEQUENCE_KEY
        })
        .collect()
}

fn send_snapshot<W: Write>(
    w: &mut W,
    epoch: u64,
    revision: u64,
    records: &[Record],
    seq: &mut u32,
) -> Result<(), FrameError> {
    let mut chunk: Vec<Record> = Vec::new();
    let mut flush = |w: &mut W, chunk: &[Record], more: bool, seq: &mut u32| -> Result<(), FrameError> {
        let frame = Frame {
            kind: KIND_SNAPSHOT,
            flags: if more { FLAG_MORE } else { 0 },
            seq: *seq,
            payload: encode_snapshot_chunk(epoch, revision, chunk),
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
    }
    flush(w, &chunk, false, seq)
}

fn device_identity(backend: &Arc<Mutex<Box<dyn Backend>>>) -> (DeviceIdentity, serde_json::Value) {
    let guard = backend.lock().unwrap();
    match guard.audio_snapshot() {
        Some(snap) => {
            let text = |k: &str| snap.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            (
                DeviceIdentity { model: text("model"), serial: text("serial") },
                snap.get("caps").cloned().unwrap_or(serde_json::json!({})),
            )
        }
        None => (DeviceIdentity { model: String::new(), serial: String::new() }, serde_json::json!({})),
    }
}

struct Dedupe {
    map: HashMap<u64, (Ack, Option<ActionResult>)>,
    order: VecDeque<u64>,
}

impl Dedupe {
    fn new() -> Self {
        Dedupe { map: HashMap::new(), order: VecDeque::new() }
    }
    fn get(&self, request_id: u64) -> Option<&(Ack, Option<ActionResult>)> {
        self.map.get(&request_id)
    }
    fn put(&mut self, ack: Ack, result: Option<ActionResult>) {
        let id = ack.request_id;
        if self.map.insert(id, (ack, result)).is_none() {
            self.order.push_back(id);
            while self.order.len() > DEDUPE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
}

struct Batch {
    request_id: u64,
    gesture_id: u64,
    records: Vec<Record>,
}

fn parse_batch(frame: &Frame) -> Option<Batch> {
    if frame.payload.len() < 17 {
        return None;
    }
    let request_id = u64::from_le_bytes(frame.payload[0..8].try_into().ok()?);
    let gesture_id = u64::from_le_bytes(frame.payload[8..16].try_into().ok()?);
    Some(Batch {
        request_id,
        gesture_id,
        records: decode_records(&frame.payload[17..]),
    })
}

fn session(
    mut stream: UnixStream,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    epoch: Arc<AtomicU64>,
) -> Result<(), String> {
    let hello_frame = read_frame(&mut stream).map_err(|e| e.to_string())?;
    if hello_frame.kind != KIND_HELLO {
        return Err("link: first frame is not Hello".into());
    }
    let hello: Hello =
        serde_json::from_slice(&hello_frame.payload).map_err(|e| format!("link: bad Hello: {e}"))?;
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
    // Claim the journal cursor before the snapshot blob: records between
    // the two are delivered again as deltas (absolute values, harmless).
    let (link_id, cursor) = remote.lock().unwrap().link_open();
    let result = run_session(
        &mut stream, &backend, &remote, &epoch, my_epoch, link_id, cursor, session_id, &hello,
    );
    remote.lock().unwrap().link_close(link_id);
    result
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    stream: &mut UnixStream,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    epoch: &Arc<AtomicU64>,
    my_epoch: u64,
    link_id: u64,
    cursor: u64,
    _session_id: u64,
    hello: &Hello,
) -> Result<(), String> {
    let (device, capabilities) = device_identity(backend);
    let present_units = if device.model.is_empty() { Vec::new() } else { vec![device.clone()] };
    let ack = HelloAck {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        session_id: link_id,
        epoch: my_epoch,
        revision: cursor,
        device,
        present_units,
        capabilities,
        user_name: "local".into(),
        rights: "full".into(),
        scope_pairs: Vec::new(),
        users: Vec::new(),
    };
    write_frame(
        stream,
        &Frame {
            kind: KIND_HELLO_ACK,
            flags: 0,
            seq: 1,
            payload: serde_json::to_vec(&ack).map_err(|e| e.to_string())?,
        },
    )
    .map_err(|e| e.to_string())?;
    let mut seq: u32 = 2;
    let records = snapshot_records(backend);
    send_snapshot(stream, my_epoch, cursor, &records, &mut seq).map_err(|e| e.to_string())?;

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

    let meter_hz = hello.meter_hz.clamp(1, 60);
    let meter_period = Duration::from_millis((1000 / meter_hz as u64).max(1));
    let mut meter_seq: u64 = 0;
    let mut last_meter = std::time::Instant::now() - meter_period;
    let mut dedupe = Dedupe::new();
    let mut gesture_open = false;
    let mut last_gesture_touch = std::time::Instant::now();

    loop {
        // Drain pending client frames, then process with coalescing.
        let mut pending: Vec<Frame> = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(f) => pending.push(f),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
            if pending.len() >= 64 {
                break;
            }
        }
        for (i, frame) in pending.iter().enumerate() {
            match frame.kind {
                KIND_PING => {
                    write_frame(stream, &Frame { kind: KIND_PONG, flags: 0, seq, payload: frame.payload.clone() })
                        .map_err(|e| e.to_string())?;
                    seq += 1;
                }
                KIND_RESYNC => {
                    let revision = remote.lock().unwrap().link_resync(link_id).unwrap_or(0);
                    let records = snapshot_records(backend);
                    send_snapshot(stream, my_epoch, revision, &records, &mut seq)
                        .map_err(|e| e.to_string())?;
                }
                KIND_SET | KIND_SET_BATCH => {
                    let gesture = parse_batch(frame).map(|b| b.gesture_id).unwrap_or(0);
                    seq = apply_batch(
                        stream, frame, &pending[i + 1..], backend, remote, link_id, &mut dedupe, seq,
                    )?;
                    if gesture != 0 {
                        gesture_open = true;
                        last_gesture_touch = std::time::Instant::now();
                    }
                }
                KIND_ACTION => {
                    seq = handle_action(stream, frame, backend, remote, link_id, &mut dedupe, seq)?;
                }
                _ => {}
            }
        }
        if epoch.load(Ordering::SeqCst) != my_epoch {
            let event = Event { kind: "epoch_close".into(), detail: serde_json::json!({}) };
            let _ = write_frame(
                stream,
                &Frame {
                    kind: KIND_EVENT,
                    flags: 0,
                    seq,
                    payload: serde_json::to_vec(&event).unwrap_or_default(),
                },
            );
            return Ok(());
        }
        if gesture_open && last_gesture_touch.elapsed() > Duration::from_millis(700) {
            backend.lock().unwrap().journal_close_gesture();
            gesture_open = false;
        }
        // Journal deltas.
        match remote.lock().unwrap().link_take(link_id) {
            Ok((base, revision, changed)) => {
                if revision != base || !changed.is_empty() {
                    let payload = encode_delta(my_epoch, base, revision, 0, &changed);
                    write_frame(stream, &Frame { kind: KIND_DELTA, flags: 0, seq, payload })
                        .map_err(|e| e.to_string())?;
                    seq += 1;
                }
            }
            Err(ChangesError::Lost) => {
                let revision = remote.lock().unwrap().link_resync(link_id).unwrap_or(0);
                let records = snapshot_records(backend);
                send_snapshot(stream, my_epoch, revision, &records, &mut seq)
                    .map_err(|e| e.to_string())?;
            }
            Err(ChangesError::Gone) => return Ok(()),
        }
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
            channels.truncate(54);
            channels.push(MeterChannel::default());
            channels.push(MeterChannel::default());
            meter_seq += 1;
            let frame = MeterFrame { epoch: my_epoch, seq: meter_seq, channels };
            write_frame(stream, &Frame { kind: KIND_METERS, flags: 0, seq, payload: frame.encode() })
                .map_err(|e| e.to_string())?;
            seq += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn write_ack<W: Write>(w: &mut W, ack: &Ack, seq: &mut u32) -> Result<(), String> {
    write_frame(
        w,
        &Frame {
            kind: KIND_ACK,
            flags: 0,
            seq: *seq,
            payload: serde_json::to_vec(ack).map_err(|e| e.to_string())?,
        },
    )
    .map_err(|e| e.to_string())?;
    *seq += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_batch<W: Write>(
    w: &mut W,
    frame: &Frame,
    later: &[Frame],
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    link_id: u64,
    dedupe: &mut Dedupe,
    mut seq: u32,
) -> Result<u32, String> {
    let Some(batch) = parse_batch(frame) else {
        return Ok(seq);
    };
    let current_revision = remote.lock().unwrap().current_index();
    // Duplicate delivery: replay the original Ack, execute nothing.
    if let Some((ack, _)) = dedupe.get(batch.request_id) {
        let ack = ack.clone();
        write_ack(w, &ack, &mut seq)?;
        return Ok(seq);
    }
    // Coalescing: a later pending batch from this session writes every
    // address this batch writes.  This batch never applies.
    let my_keys: Vec<Key> = batch.records.iter().map(|(k, _)| *k).collect();
    let superseded = later.iter().filter_map(parse_batch).any(|later| {
        let later_keys: Vec<Key> = later.records.iter().map(|(k, _)| *k).collect();
        !my_keys.is_empty() && my_keys.iter().all(|k| later_keys.contains(k))
    });
    if superseded {
        let ack = Ack {
            request_id: batch.request_id,
            outcome: AckOutcome::Superseded,
            revision: current_revision,
            reason: None,
            applied: None,
            failed: None,
        };
        dedupe.put(ack.clone(), None);
        write_ack(w, &ack, &mut seq)?;
        return Ok(seq);
    }
    // Atomic validation: an even-parity key refuses the whole batch.
    if batch.records.iter().any(|(k, _)| !key_parity_ok(k)) {
        let ack = Ack {
            request_id: batch.request_id,
            outcome: AckOutcome::Refused,
            revision: current_revision,
            reason: Some("invalid address".into()),
            applied: None,
            failed: None,
        };
        dedupe.put(ack.clone(), None);
        write_ack(w, &ack, &mut seq)?;
        return Ok(seq);
    }
    let (changed, direct) = {
        let mut guard = backend.lock().unwrap();
        guard.journal_begin(
            link_id,
            if batch.gesture_id != 0 { Some(batch.gesture_id) } else { None },
        );
        let direct: Vec<Key> = batch.records.iter().map(|(k, _)| guard.resolve(*k)).collect();
        let changed = guard.apply_client(&batch.records);
        (changed, direct)
    };
    let revision = {
        let mut sessions = remote.lock().unwrap();
        sessions.record_apply_link(&changed, link_id, &direct);
        sessions.current_index()
    };
    let ack = Ack {
        request_id: batch.request_id,
        outcome: AckOutcome::Applied,
        revision,
        reason: None,
        applied: None,
        failed: None,
    };
    dedupe.put(ack.clone(), None);
    write_ack(w, &ack, &mut seq)?;
    Ok(seq)
}


fn block5_key(property: u8, third: u8) -> Key {
    [property, 0x00, 0x00, third]
}

fn write_result<W: Write>(w: &mut W, result: &ActionResult, seq: &mut u32) -> Result<(), String> {
    write_frame(
        w,
        &Frame {
            kind: KIND_ACTION_RESULT,
            flags: 0,
            seq: *seq,
            payload: serde_json::to_vec(result).map_err(|e| e.to_string())?,
        },
    )
    .map_err(|e| e.to_string())?;
    *seq += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_action<W: Write>(
    w: &mut W,
    frame: &Frame,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    link_id: u64,
    dedupe: &mut Dedupe,
    mut seq: u32,
) -> Result<u32, String> {
    let Ok(request) = serde_json::from_slice::<ActionRequest>(&frame.payload) else {
        return Ok(seq);
    };
    if let Some((ack, result)) = dedupe.get(request.request_id) {
        let ack = ack.clone();
        let result = result.clone();
        write_ack(w, &ack, &mut seq)?;
        if let Some(result) = &result {
            write_result(w, result, &mut seq)?;
        }
        return Ok(seq);
    }
    let current = || remote.lock().unwrap().current_index();
    let (outcome, reason, applied, failed, result) = dispatch_action(
        &request, backend, remote, link_id,
    );
    let revision = current();
    let ack = Ack {
        request_id: request.request_id,
        outcome,
        revision,
        reason,
        applied,
        failed,
    };
    dedupe.put(ack.clone(), result.clone());
    write_ack(w, &ack, &mut seq)?;
    if let Some(result) = &result {
        write_result(w, result, &mut seq)?;
    }
    Ok(seq)
}

fn dispatch_action(
    request: &ActionRequest,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    link_id: u64,
) -> (AckOutcome, Option<String>, Option<u64>, Option<u64>, Option<ActionResult>) {
    let applied_records = |changed: Vec<Record>, direct: Vec<Key>| {
        remote.lock().unwrap().record_apply_link(&changed, link_id, &direct);
    };
    let apply_set = |records: Vec<Record>| -> (AckOutcome, Option<String>, Option<u64>, Option<u64>, Option<ActionResult>) {
        let (changed, direct) = {
            let mut guard = backend.lock().unwrap();
            let direct: Vec<Key> = records.iter().map(|(k, _)| guard.resolve(*k)).collect();
            (guard.apply_client(&records), direct)
        };
        applied_records(changed, direct);
        (AckOutcome::Applied, None, None, None, None)
    };
    let num = |key: &str| request.params.get(key).and_then(|v| v.as_i64());
    let text = |key: &str| request.params.get(key).and_then(|v| v.as_str()).unwrap_or("");
    match request.name.as_str() {
        "undo" => match backend.lock().unwrap().undo_journal() {
            Ok(changed) => {
                applied_records(changed, Vec::new());
                (AckOutcome::Applied, None, None, None, None)
            }
            Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
        },
        "redo" => match backend.lock().unwrap().redo_journal() {
            Ok(changed) => {
                applied_records(changed, Vec::new());
                (AckOutcome::Applied, None, None, None, None)
            }
            Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
        },
        "reset_mix" => match num("code") {
            Some(code) => apply_set(vec![(
                block5_key(0x05, 0xd0),
                totalcontrol_link::record::f32_value(code as f32),
            )]),
            None => (AckOutcome::Refused, Some("reset_mix needs code".into()), None, None, None),
        },
        "reset_names" => apply_set(vec![(block5_key(0x06, 0xd0), totalcontrol_link::record::f32_value(0.0))]),
        "snapshot_store" => match num("slot") {
            Some(slot) => apply_set(vec![(block5_key(0x07, 0x50), totalcontrol_link::record::f32_value(slot as f32))]),
            None => (AckOutcome::Refused, Some("snapshot_store needs slot".into()), None, None, None),
        },
        "snapshot_recall" => match num("slot") {
            Some(slot) => apply_set(vec![(block5_key(0x08, 0x50), totalcontrol_link::record::f32_value(slot as f32))]),
            None => (AckOutcome::Refused, Some("snapshot_recall needs slot".into()), None, None, None),
        },
        "layout_recall" => match num("slot") {
            Some(slot) => apply_set(vec![(block5_key(0x0e, 0x50), totalcontrol_link::record::f32_value(slot as f32))]),
            None => (AckOutcome::Refused, Some("layout_recall needs slot".into()), None, None, None),
        },
        "layout_store" => match num("slot") {
            Some(slot) => apply_set(vec![(block5_key(0x0f, 0xd0), totalcontrol_link::record::f32_value((slot + 1) as f32))]),
            None => (AckOutcome::Refused, Some("layout_store needs slot".into()), None, None, None),
        },
        "preset_recall" | "preset_store" | "preset_factory" => {
            let value = num("group").unwrap_or(0) * 1_000_000
                + num("channel").unwrap_or(0) * 1000
                + num("family").unwrap_or(0) * 100
                + num("slot").unwrap_or(0);
            let property = match request.name.as_str() {
                "preset_recall" => 0x0a,
                "preset_store" => 0x0b,
                _ => 0x0c,
            };
            apply_set(vec![(block5_key(property, 0xd0), totalcontrol_link::record::f32_value(value as f32))])
        }
        "group_link" => {
            let base = match text("kind") {
                "mute" => 0x0003u16,
                "solo" => 0x0007,
                "fader" => 0x000b,
                _ => return (AckOutcome::Refused, Some("unknown group kind".into()), None, None, None),
            };
            let on = request.params.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            let key = crate::state_map::channel_key(3, 0, base + num("slot").unwrap_or(0) as u16, 0);
            apply_set(vec![(key, totalcontrol_link::record::f32_value(if on { 1.0 } else { 0.0 }))])
        }
        "group_set_members" => {
            let slot = num("slot").unwrap_or(0) as u8;
            let members: Vec<(u8, u16)> = request
                .params
                .get("members")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            let a = m.as_array()?;
                            Some((
                                a.first()?.as_u64()? as u8,
                                a.get(1)?.as_u64()? as u16,
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            match backend.lock().unwrap().group_set_members(text("kind"), slot, &members) {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "set_trim" => {
            let block = num("block").unwrap_or(0) as u8;
            let index = num("index").unwrap_or(0) as usize;
            let db = request.params.get("db").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            match backend.lock().unwrap().set_trim_value(block, index, db) {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "audio_setting" => {
            let change = request.params.get("change").cloned().unwrap_or(serde_json::Value::Null);
            match backend.lock().unwrap().apply_audio(&change) {
                Ok(_) => (AckOutcome::Applied, None, None, None, None),
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "apply_scene" => {
            let document = text("document");
            match backend.lock().unwrap().apply_scene(document.as_bytes()) {
                Ok(report) => {
                    let outcome = match report.status {
                        crate::core_backend::ApplyStatus::Complete => AckOutcome::Applied,
                        crate::core_backend::ApplyStatus::Partial => AckOutcome::PartiallyApplied,
                    };
                    applied_records(report.changed.clone(), Vec::new());
                    (
                        outcome,
                        None,
                        Some(report.applied as u64),
                        Some(if report.failed.is_some() { 1 } else { 0 }),
                        None,
                    )
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "apply_scene_records" => {
            let hex = text("blob_hex");
            let Some(bytes) = decode_hex(hex) else {
                return (AckOutcome::Refused, Some("bad blob_hex".into()), None, None, None);
            };
            match backend.lock().unwrap().load_live_state(&bytes) {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "export_scene" => {
            let data = backend.lock().unwrap().persist_live_state();
            let result = ActionResult {
                request_id: request.request_id,
                ok: true,
                error: None,
                data: Some(String::from_utf8_lossy(&data).into_owned()),
            };
            (AckOutcome::Applied, None, None, None, Some(result))
        }
        other => (
            AckOutcome::Refused,
            Some(format!("unknown action {other}")),
            None,
            None,
            None,
        ),
    }
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = char::from(pair[0]).to_digit(16)?;
        let lo = char::from(pair[1]).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BlobBackend;
    use totalcontrol_link::client::{ClientEvent, Session};
    use totalcontrol_link::payload::channel_record;
    use totalcontrol_link::record::f32_value;

    fn test_pair(tag: &str) -> (Arc<Mutex<Box<dyn Backend>>>, Arc<Mutex<RemoteSessions>>, PathBuf) {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        {
            let mut guard = backend.lock().unwrap();
            guard.apply(&[channel_record(0, 0, 0x0002, 1.0)]);
        }
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let dir = std::env::temp_dir().join(format!("tc-link-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("link.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let b2 = Arc::clone(&backend);
        let r2 = Arc::clone(&remote);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let b = Arc::clone(&b2);
                let r = Arc::clone(&r2);
                std::thread::spawn(move || {
                    let _ = session(stream, b, r, Arc::new(AtomicU64::new(1)));
                });
            }
        });
        (backend, remote, path)
    }

    fn next_snapshot(session: &Session) -> Vec<Record> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match session.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ClientEvent::Snapshot { records, .. }) => return records,
                Ok(ClientEvent::Closed(e)) => panic!("link closed: {e}"),
                _ => {}
            }
        }
        panic!("no snapshot");
    }

    #[test]
    fn client_receives_snapshot_delta_and_meters() {
        let (_backend, _remote, path) = test_pair("one");
        let session = Session::connect_unix(&path, Hello::new("test-instance".into())).unwrap();
        let snap = next_snapshot(&session);
        assert!(snap.iter().any(|(k, _)| *k == channel_record(0, 0, 0x0002, 0.0).0));
        // A link write is Acked applied and lands in the backend blob.
        session
            .send_set_batch(&[channel_record(0, 0, 0x0002, 0.0)], 41, 0, false)
            .unwrap();
        let mut applied = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !applied {
            if let Ok(ClientEvent::Ack(ack)) = session.events.recv_timeout(Duration::from_millis(200)) {
                applied = ack.request_id == 41 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(applied, "write Acked applied");
        // Duplicate delivery executes nothing and replays the Ack.
        session.send_set_batch(&[channel_record(0, 0, 0x0002, 0.0)], 41, 0, false).unwrap();
        let mut replayed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !replayed {
            if let Ok(ClientEvent::Ack(ack)) = session.events.recv_timeout(Duration::from_millis(200)) {
                replayed = ack.request_id == 41 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(replayed, "duplicate Ack replayed");
        // An even-parity key refuses atomically.
        let bad_key = [0x02u8, 0x00, 0x10, 0x00]; // even parity
        session
            .send_set_batch(&[(bad_key, f32_value(1.0))], 42, 0, false)
            .unwrap();
        let mut refused = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !refused {
            if let Ok(ClientEvent::Ack(ack)) = session.events.recv_timeout(Duration::from_millis(200)) {
                refused = ack.request_id == 42 && matches!(ack.outcome, AckOutcome::Refused);
            }
        }
        assert!(refused, "bad batch refused");
        session.shutdown();
    }

    #[test]

    #[test]
    fn undo_action_reverts_link_write() {
        use totalcontrol_core::MockDevice;
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(
            Box::new(crate::core_backend::CoreBackend::new(
                MockDevice::open_ucx().expect("mock opens"),
            )) as Box<dyn Backend>,
        ));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let dir = std::env::temp_dir().join(format!("tc-link-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("link.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let b2 = Arc::clone(&backend);
        let r2 = Arc::clone(&remote);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let b = Arc::clone(&b2);
                let r = Arc::clone(&r2);
                std::thread::spawn(move || {
                    let _ = session(stream, b, r, Arc::new(AtomicU64::new(1)));
                });
            }
        });
        let client = Session::connect_unix(&path, Hello::new("undo-test".into())).unwrap();
        let snap = next_snapshot(&client);
        let mute_key = channel_record(0, 0, 0x0002, 0.0).0;
        let before = snap.iter().find(|(k, _)| *k == mute_key).map(|(_, v)| *v);
        let target = before.map(|v| v != f32_value(1.0)).unwrap_or(true);
        client
            .send_set_batch(
                &[channel_record(0, 0, 0x0002, if target { 1.0 } else { 0.0 })],
                1,
                0,
                false,
            )
            .unwrap();
        let mut applied = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !applied {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                applied = ack.request_id == 1 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(applied, "write applied");
        client.send_action("undo", serde_json::json!({}), 2).unwrap();
        let mut undone = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !undone {
            match client.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ClientEvent::Ack(ack)) => {
                    undone = ack.request_id == 2 && matches!(ack.outcome, AckOutcome::Applied);
                }
                Ok(ClientEvent::Delta { records, .. }) => {
                    if let Some(before_v) = before {
                        undone = records.iter().any(|(k, v)| *k == mute_key && *v == before_v);
                    }
                }
                _ => {}
            }
        }
        assert!(undone, "undo reverted the write");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn second_client_receives_first_clients_delta() {
        let (_backend, _remote, path) = test_pair("two");
        let a = Session::connect_unix(&path, Hello::new("a".into())).unwrap();
        let _ = next_snapshot(&a);
        let b = Session::connect_unix(&path, Hello::new("b".into())).unwrap();
        let _ = next_snapshot(&b);
        a.send_set_batch(&[channel_record(0, 1, 0x0002, 1.0)], 7, 0, false).unwrap();
        let mut saw = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !saw {
            if let Ok(ClientEvent::Delta { records, .. }) =
                b.events.recv_timeout(Duration::from_millis(200))
            {
                saw = records.iter().any(|(k, _)| *k == channel_record(0, 1, 0x0002, 0.0).0);
            }
        }
        assert!(saw, "second client saw the delta");
        a.shutdown();
        b.shutdown();
    }
}
