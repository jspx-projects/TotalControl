//! Native GUI link listener (CLIENT-SPEC).
//!
//! Handshake, snapshot, journal deltas broadcast to every session, meter
//! frames, atomic link writes with Ack/superseded/dedupe outcomes,
//! named actions, the settings plane, and the dialog plane
//! (startup-mismatch presentation).  One writer thread per session
//! owns the stream; broadcasts go through the writer registry.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use totalcontrol_link::frame::*;
use totalcontrol_link::payload::*;
use totalcontrol_link::record::{decode_records, Key, Record};

use crate::backend::Backend;
use crate::meter;
use crate::mismatch::Slot as MismatchSlot;
use crate::remote_session::{ChangesError, RemoteSessions};
use crate::tcs_settings::{Rights, Settings as TcsSettings};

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
/// Unix time in milliseconds, for correlating the env-gated trace hooks
/// across processes when measuring end-to-end lag.
fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

const DEDUPE_CAP: usize = 4096;

/// Bound of one session outbound queue.
const OUT_QUEUE_CAP: usize = 2048;

/// One session outbound queue.
/// Meter frames are latest-only: enqueueing a meter frame drops
/// every queued meter frame first. A non-meter frame at the bound
/// closes the queue; the session ends and reconnect resyncs.
pub struct OutQueue {
    queue: Mutex<(VecDeque<Frame>, bool)>,
    ready: Condvar,
}

impl OutQueue {
    pub fn new() -> Self {
        OutQueue {
            queue: Mutex::new((VecDeque::new(), false)),
            ready: Condvar::new(),
        }
    }

    pub fn push(&self, frame: Frame) -> Result<(), String> {
        let mut guard = self.queue.lock().unwrap();
        if guard.1 {
            return Err("session outbound queue closed".into());
        }
        if frame.kind == KIND_METERS {
            guard.0.retain(|queued| queued.kind != KIND_METERS);
            if guard.0.len() >= OUT_QUEUE_CAP {
                return Ok(());
            }
        } else if guard.0.len() >= OUT_QUEUE_CAP {
            guard.1 = true;
            self.ready.notify_all();
            return Err("session outbound queue full".into());
        }
        guard.0.push_back(frame);
        self.ready.notify_one();
        Ok(())
    }

    pub fn pop(&self) -> Option<Frame> {
        let mut guard = self.queue.lock().unwrap();
        loop {
            if let Some(frame) = guard.0.pop_front() {
                return Some(frame);
            }
            if guard.1 {
                return None;
            }
            guard = self.ready.wait(guard).unwrap();
        }
    }

    pub fn close(&self) {
        let mut guard = self.queue.lock().unwrap();
        guard.1 = true;
        self.ready.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.queue.lock().unwrap().1
    }
}

/// Session writer registry: link id, authenticated user name
/// where present, and the session outbound queue.
pub type Writers = Arc<Mutex<Vec<(u64, Option<String>, Arc<OutQueue>)>>>;

/// Close every authenticated link session.
/// Called when the user list changes. Unix sessions carry no
/// user name and stay open.
pub fn close_authenticated_sessions(writers: &Writers) {
    let guard = writers.lock().unwrap();
    for (_, user, queue) in guard.iter() {
        if user.is_some() {
            queue.close();
        }
    }
}

/// Cross-reconnect Ack dedupe, keyed by (instance id, request id).
struct DedupeStore {
    map: HashMap<(String, u64), (Ack, Option<ActionResult>)>,
    order: VecDeque<(String, u64)>,
}

impl DedupeStore {
    fn new() -> Self {
        DedupeStore {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, instance: &str, request_id: u64) -> Option<(Ack, Option<ActionResult>)> {
        self.map.get(&(instance.to_string(), request_id)).cloned()
    }

    fn put(&mut self, instance: &str, ack: Ack, result: Option<ActionResult>) {
        let key = (instance.to_string(), ack.request_id);
        if self.map.insert(key.clone(), (ack, result)).is_none() {
            self.order.push_back(key);
            while self.order.len() > DEDUPE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
}

#[derive(Default)]
struct DialogState {
    gen: u64,
    /// The mismatch slot generation this dialog instance answers.
    mismatch_gen: u64,
    key: String,
    presenter: Option<u64>,
    reoffer_epoch: u64,
    offered: HashMap<u64, (u64, u64)>,
}

pub(crate) struct Shared {
    writers: Writers,
    dialog: Arc<Mutex<DialogState>>,
    page_revisions: Arc<Mutex<HashMap<String, u64>>>,
    engine: Arc<EngineShared>,
    dedupe: Arc<Mutex<DedupeStore>>,
    units: Arc<UnitsSlot>,
    served_mock: Arc<std::sync::atomic::AtomicBool>,
    switch: crate::settings::SwitchFn,
    /// The last engine-status text and when it was built. The status is
    /// global, so sessions share one build per 250 ms window instead of
    /// rebuilding (and re-enumerating audio state) per session.
    engine_cache: Mutex<Option<(std::time::Instant, String)>>,
}

impl Shared {
    fn engine_status_text(
        &self,
        backend: &Arc<Mutex<Box<dyn Backend>>>,
        settings: &Arc<Mutex<TcsSettings>>,
    ) -> String {
        if let Ok(guard) = self.engine_cache.lock() {
            if let Some((built, text)) = guard.as_ref() {
                if built.elapsed() < Duration::from_millis(250) {
                    return text.clone();
                }
            }
        }
        let text = serde_json::to_string(&engine_status_json(backend, &self.engine, settings))
            .unwrap_or_default();
        if let Ok(mut guard) = self.engine_cache.lock() {
            *guard = Some((std::time::Instant::now(), text.clone()));
        }
        text
    }
}

/// The mock unit entry every present list carries. Model naming must
/// match what a mock-served session reports as its device model.
pub const MOCK_MODEL: &str = "Fireface UCX";

/// The present-unit list and served identity, updated by the
/// supervisor as hardware appears and disappears. The version bumps
/// only on an actual change; link sessions turn a bump into one
/// `units_changed` event.
pub struct UnitsSlot {
    data: Mutex<UnitsData>,
    version: std::sync::atomic::AtomicU64,
}

#[derive(Clone, Default)]
pub struct UnitsData {
    pub present: Vec<totalcontrol_link::payload::DeviceIdentity>,
    pub served: Option<totalcontrol_link::payload::DeviceIdentity>,
}

impl UnitsSlot {
    pub fn new() -> Self {
        UnitsSlot {
            data: Mutex::new(UnitsData {
                present: vec![mock_identity()],
                served: None,
            }),
            version: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn set(&self, data: UnitsData) {
        let mut guard = self.data.lock().unwrap();
        if guard.present != data.present || guard.served != data.served {
            *guard = data;
            self.version.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn snapshot(&self) -> (u64, UnitsData) {
        (
            self.version.load(Ordering::Relaxed),
            self.data.lock().unwrap().clone(),
        )
    }
}

/// The mock unit's wire identity.
pub fn mock_identity() -> totalcontrol_link::payload::DeviceIdentity {
    totalcontrol_link::payload::DeviceIdentity {
        model: MOCK_MODEL.to_string(),
        serial: String::new(),
        mock: true,
        incompatible: false,
        profile_id: Some(
            totalcontrol_core::profile::ProfileId::UcxIf0
                .label()
                .to_string(),
        ),
        firmware: None,
        hardware_revision: None,
    }
}

pub fn broadcast(writers: &Writers, frame: Frame, exclude: Option<u64>) {
    let guard = writers.lock().unwrap();
    for (id, _, tx) in guard.iter() {
        if exclude != Some(*id) {
            let _ = tx.push(frame.clone());
        }
    }
}

/// Whether one record is inside a user's rights (CLIENT-SPEC §10).
pub(crate) fn record_allowed(record: &Record, rights: &Rights) -> bool {
    match rights {
        Rights::Full => true,
        Rights::ViewOnly => false,
        Rights::Scoped(pairs) => {
            let key = &record.0;
            // Mixer cells and the output-fader block share the
            // `00 <dest> <channel> <kind>` shape (kind bit 6 set).
            if key[0] <= 2 && key[3] & 0x40 != 0 {
                let pair = if key[1] >= 2 {
                    ((key[1] - 2) / 2) as u32
                } else {
                    (key[2] / 2) as u32
                };
                return pairs.contains(&pair);
            }
            let element = u16::from_le_bytes([key[2], key[3]]);
            let block = (element >> 12) & 0x7;
            let property = u16::from_le_bytes([key[0], key[1]]);
            let channel = ((element >> 4) & 0xff) as u32;
            match block {
                2 => property == 0x0002 && pairs.contains(&(channel / 2)),
                3 => property == 0x0027,
                _ => false,
            }
        }
    }
}

/// Serve link sessions for the whole server run.
pub fn serve(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    epoch: Arc<AtomicU64>,
    settings: Arc<Mutex<TcsSettings>>,
    mismatch: Arc<MismatchSlot>,
    endpoint: String,
    engine: Arc<EngineShared>,
    writers: Writers,
    simulated: bool,
    units: Arc<UnitsSlot>,
    served_mock: Arc<std::sync::atomic::AtomicBool>,
    switch: crate::settings::SwitchFn,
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
    let shared = Arc::new(Shared {
        writers,
        dialog: Arc::new(Mutex::new(DialogState::default())),
        page_revisions: Arc::new(Mutex::new(HashMap::new())),
        engine,
        dedupe: Arc::new(Mutex::new(DedupeStore::new())),
        units,
        served_mock,
        switch,
        engine_cache: Mutex::new(None),
    });
    let tcp_enabled = settings
        .lock()
        .unwrap()
        .extra
        .get("link_tcp_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let tcp_port = settings
        .lock()
        .unwrap()
        .extra
        .get("link_port")
        .and_then(|v| v.as_u64())
        .unwrap_or(7011) as u16;
    {
        let backend = Arc::clone(&backend);
        let remote = Arc::clone(&remote);
        let epoch = Arc::clone(&epoch);
        let settings = Arc::clone(&settings);
        let mismatch = Arc::clone(&mismatch);
        let shared = Arc::clone(&shared);
        let endpoint = endpoint.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let reader = match stream.try_clone() {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let backend = Arc::clone(&backend);
                let remote = Arc::clone(&remote);
                let epoch = Arc::clone(&epoch);
                let settings = Arc::clone(&settings);
                let mismatch = Arc::clone(&mismatch);
                let shared = Arc::clone(&shared);
                let endpoint = endpoint.clone();
                std::thread::spawn(move || {
                    let _ = session(
                        Box::new(reader),
                        Box::new(stream),
                        PeerInfo { tcp: false, loopback: true },
                        backend, remote, epoch, settings, mismatch, endpoint, shared,
                    );
                });
            }
        });
    }
    if tcp_enabled {
        match std::net::TcpListener::bind(("0.0.0.0", tcp_port)) {
            Ok(listener) => {
                log::info!("link: TCP listening on 0.0.0.0:{tcp_port}");
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let peer = stream.peer_addr().ok();
                    let loopback = peer.is_some_and(|a| a.ip().is_loopback());
                    let reader = match stream.try_clone() {
                        Ok(r) => r,
                        Err(_) => continue,
                    };
                    let backend = Arc::clone(&backend);
                    let remote = Arc::clone(&remote);
                    let epoch = Arc::clone(&epoch);
                    let settings = Arc::clone(&settings);
                    let mismatch = Arc::clone(&mismatch);
                    let shared = Arc::clone(&shared);
                    let endpoint = endpoint.clone();
                    std::thread::spawn(move || {
                        let _ = session(
                            Box::new(reader),
                            Box::new(stream),
                            PeerInfo { tcp: true, loopback },
                            backend, remote, epoch, settings, mismatch, endpoint, shared,
                        );
                    });
                }
            }
            Err(e) => log::error!("link: cannot bind TCP {tcp_port}: {e}"),
        }
    }
}

struct PeerInfo {
    tcp: bool,
    loopback: bool,
}

fn snapshot_records(backend: &Arc<Mutex<Box<dyn Backend>>>) -> Vec<Record> {
    let mut guard = backend.lock().unwrap();
    guard.refresh_derived();
    decode_records(&guard.blob())
        .into_iter()
        .filter(|(k, _)| {
            *k != totalcontrol_link::record::SESSION_ID_KEY
                && *k != totalcontrol_link::record::SEQUENCE_KEY
        })
        .collect()
}

fn send_snapshot(
    tx: &Arc<OutQueue>,
    epoch: u64,
    revision: u64,
    records: &[Record],
) -> Result<(), String> {
    let mut chunk: Vec<Record> = Vec::new();
    for record in records {
        if !chunk.is_empty() && 16 + (chunk.len() + 1) * 8 > MAX_SNAPSHOT_PAYLOAD {
            tx.push(Frame {
                kind: KIND_SNAPSHOT,
                flags: FLAG_MORE,
                seq: 0,
                payload: encode_snapshot_chunk(epoch, revision, &chunk),
            })
            .map_err(|e| e.to_string())?;
            chunk.clear();
        }
        chunk.push(*record);
    }
    tx.push(Frame {
        kind: KIND_SNAPSHOT,
        flags: 0,
        seq: 0,
        payload: encode_snapshot_chunk(epoch, revision, &chunk),
    })
    .map_err(|e| e.to_string())
}

fn device_identity(backend: &Arc<Mutex<Box<dyn Backend>>>) -> (DeviceIdentity, serde_json::Value) {
    let guard = backend.lock().unwrap();
    let profile_id = guard
        .arc_profile_id()
        .map(|id| id.label().to_string());
    match guard.audio_snapshot() {
        Some(snap) => {
            let text = |k: &str| snap.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let firmware = snap.get("firmware").and_then(|v| v.as_u64()).map(|v| v as u32);
            let hardware_revision = snap.get("hardware_revision").and_then(|v| v.as_u64()).map(|v| v as u32);
            (
                DeviceIdentity { model: text("model"), serial: text("serial"), mock: false, incompatible: false, profile_id, firmware, hardware_revision },
                snap.get("caps").cloned().unwrap_or(serde_json::json!({})),
            )
        }
        None => (DeviceIdentity { model: String::new(), serial: String::new(), mock: false, incompatible: false, profile_id, firmware: None, hardware_revision: None }, serde_json::json!({})),
    }
}

fn served_unit_key(backend: &Arc<Mutex<Box<dyn Backend>>>) -> String {
    let guard = backend.lock().unwrap();
    match guard.audio_snapshot() {
        Some(snap) => {
            let model = snap.get("model").and_then(|v| v.as_str()).unwrap_or("");
            let serial = snap.get("serial").and_then(|v| v.as_str());
            totalcontrol_core::workspace::unit_key(model, serial)
        }
        None => String::new(),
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

fn send(out: &Arc<OutQueue>, frame: Frame) -> Result<(), String> {
    out.push(frame)
}

fn write_ack(tx: &Arc<OutQueue>, ack: &Ack) -> Result<(), String> {
    send(
        tx,
        Frame {
            kind: KIND_ACK,
            flags: 0,
            seq: 0,
            payload: serde_json::to_vec(ack).map_err(|e| e.to_string())?,
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn session(
    mut reader: Box<dyn std::io::Read + Send>,
    mut writer: Box<dyn std::io::Write + Send>,
    peer: PeerInfo,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    epoch: Arc<AtomicU64>,
    settings: Arc<Mutex<TcsSettings>>,
    mismatch: Arc<MismatchSlot>,
    endpoint: String,
    shared: Arc<Shared>,
) -> Result<(), String> {
    let hello_frame = read_frame(&mut reader).map_err(|e| e.to_string())?;
    if hello_frame.kind != KIND_HELLO {
        return Err("link: first frame is not Hello".into());
    }
    let hello: Hello =
        serde_json::from_slice(&hello_frame.payload).map_err(|e| format!("link: bad Hello: {e}"))?;
    if hello.version_major != VERSION_MAJOR {
        let _ = write_frame(
            &mut writer,
            &Frame {
                kind: KIND_ERROR,
                flags: 0,
                seq: 0,
                payload: format!("unsupported protocol major {}", hello.version_major).into_bytes(),
            },
        );
        return Err("link: version refused".into());
    }
    // Authentication and rights (CLIENT-SPEC §2, §10).
    let mut rights = Rights::Full;
    let mut user_name = "local".to_string();
    let mut authenticated = false;
    if peer.tcp {
        let named = hello.user_name.as_deref().filter(|s| !s.is_empty());
        match named {
            Some(name) => {
                let users = settings.lock().unwrap().users();
                let Some(user) = users.iter().find(|u| u.name == name) else {
                    let _ = write_frame(
                        &mut writer,
                        &Frame { kind: KIND_ERROR, flags: 0, seq: 0, payload: b"unknown user".to_vec() },
                    );
                    return Err("link: unknown user".into());
                };
                let seed = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                let mut nonce = Vec::with_capacity(16);
                nonce.extend_from_slice(&seed.to_be_bytes());
                nonce.extend_from_slice(&(seed ^ nanos).to_be_bytes());
                let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
                write_frame(
                    &mut writer,
                    &Frame {
                        kind: KIND_AUTH_CHALLENGE,
                        flags: 0,
                        seq: 0,
                        payload: serde_json::to_vec(&totalcontrol_link::payload::AuthChallenge { nonce: nonce_hex })
                            .map_err(|e| e.to_string())?,
                    },
                )
                .map_err(|e| e.to_string())?;
                let proof_frame = read_frame(&mut reader).map_err(|e| e.to_string())?;
                if proof_frame.kind != KIND_AUTH_PROOF {
                    return Err("link: expected auth proof".into());
                }
                let proof: totalcontrol_link::payload::AuthProof =
                    serde_json::from_slice(&proof_frame.payload).map_err(|e| e.to_string())?;
                let expected = crate::tcs_settings::auth_proof(&user.token_hash, &nonce);
                if proof.proof != expected {
                    let _ = write_frame(
                        &mut writer,
                        &Frame { kind: KIND_ERROR, flags: 0, seq: 0, payload: b"authentication failed".to_vec() },
                    );
                    return Err("link: authentication failed".into());
                }
                rights = user.rights.clone();
                user_name = name.to_string();
                authenticated = true;
            }
            None if !peer.loopback => {
                let _ = write_frame(
                    &mut writer,
                    &Frame { kind: KIND_ERROR, flags: 0, seq: 0, payload: b"authentication required".to_vec() },
                );
                return Err("link: authentication required".into());
            }
            None => {}
        }
    }
    // Clamp a scoped right to the pairs the served unit has.
    if let Rights::Scoped(pairs) = &mut rights {
        let records = snapshot_records(&backend);
        let (identity, _) = device_identity(&backend);
        let model = if identity.model.is_empty() {
            "Fireface UCX"
        } else {
            identity.model.as_str()
        };
        let scene = totalcontrol_link::project::records_to_scene(model, &records);
        let pair_count = (scene.outputs.len() / 2) as u32;
        pairs.retain(|p| *p < pair_count);
        if pairs.is_empty() {
            rights = Rights::ViewOnly;
        }
    }
    let session_id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    let my_epoch = epoch.load(Ordering::SeqCst);
    let (link_id, cursor) = remote.lock().unwrap().link_open();
    let out_queue = Arc::new(OutQueue::new());
    {
        let queue = Arc::clone(&out_queue);
        std::thread::spawn(move || {
            let mut w = writer;
            let mut seq: u32 = 0;
            while let Some(mut frame) = queue.pop() {
                frame.seq = seq;
                seq = seq.wrapping_add(1);
                if write_frame(&mut w, &frame).is_err() {
                    queue.close();
                    return;
                }
            }
        });
    }
    {
        let mut writers = shared.writers.lock().unwrap();
        let registered_user = if authenticated {
            Some(user_name.clone())
        } else {
            None
        };
        writers.push((link_id, registered_user, Arc::clone(&out_queue)));
    }
    let out_tx = out_queue;
    let result = run_session(
        &out_tx, reader, &backend, &remote, &epoch, &settings, &mismatch, &endpoint, &shared,
        my_epoch, link_id, cursor, session_id, &hello, &rights, &user_name,
    );
    {
        let mut writers = shared.writers.lock().unwrap();
        writers.retain(|(id, _, _)| *id != link_id);
    }
    remote.lock().unwrap().link_close(link_id);
    // Presenter loss: re-offer the dialog to the remaining clients.
    {
        let mut dialog = shared.dialog.lock().unwrap();
        if dialog.presenter == Some(link_id) {
            dialog.presenter = None;
            dialog.reoffer_epoch += 1;
            let id = dialog.gen;
            drop(dialog);
            broadcast(
                &shared.writers,
                Frame {
                    kind: KIND_DIALOG_CLOSED,
                    flags: 0,
                    seq: 0,
                    payload: serde_json::to_vec(&DialogClosedMsg { id, reason: "presenter_lost".into() })
                        .unwrap_or_default(),
                },
                Some(link_id),
            );
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    out: &Arc<OutQueue>,
    reader: Box<dyn std::io::Read + Send>,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    epoch: &Arc<AtomicU64>,
    settings: &Arc<Mutex<TcsSettings>>,
    mismatch: &Arc<MismatchSlot>,
    endpoint: &str,
    shared: &Arc<Shared>,
    my_epoch: u64,
    link_id: u64,
    cursor: u64,
    _session_id: u64,
    hello: &Hello,
    rights: &Rights,
    user_name: &str,
) -> Result<(), String> {
    let (mut device, capabilities) = device_identity(backend);
    device.mock = shared
        .served_mock
        .load(std::sync::atomic::Ordering::SeqCst);
    if device.mock {
        device.model = MOCK_MODEL.to_string();
        device.serial = String::new();
        device.profile_id = mock_identity().profile_id;
    }
    let present_units = {
        let (_, data) = shared.units.snapshot();
        if data.present.is_empty() {
            if device.model.is_empty() {
                Vec::new()
            } else {
                vec![device.clone()]
            }
        } else {
            data.present
        }
    };
    let ack = HelloAck {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        session_id: link_id,
        epoch: my_epoch,
        revision: cursor,
        device,
        present_units,
        endpoint: endpoint.to_string(),
        capabilities,
        user_name: user_name.to_string(),
        rights: match rights {
            Rights::Full => "full".to_string(),
            Rights::ViewOnly => "view-only".to_string(),
            Rights::Scoped(_) => "scoped".to_string(),
        },
        scope_pairs: match rights {
            Rights::Scoped(pairs) => pairs.clone(),
            _ => Vec::new(),
        },
        users: if rights.is_full() {
            settings
                .lock()
                .unwrap()
                .users()
                .iter()
                .map(|u| UserInfo {
                    name: u.name.clone(),
                    rights: match &u.rights {
                        Rights::Full => "full".to_string(),
                        Rights::ViewOnly => "view-only".to_string(),
                        Rights::Scoped(_) => "scoped".to_string(),
                    },
                    scope_pairs: match &u.rights {
                        Rights::Scoped(pairs) => pairs.clone(),
                        _ => Vec::new(),
                    },
                })
                .collect()
        } else {
            Vec::new()
        },
    };
    send(
        out,
        Frame {
            kind: KIND_HELLO_ACK,
            flags: 0,
            seq: 0,
            payload: serde_json::to_vec(&ack).map_err(|e| e.to_string())?,
        },
    )?;
    let mut mismatch_pending = mismatch.is_pending();
    // The TCS-state snapshot goes out at connect even while a startup
    // question pends: it is the visual reference behind the dialog.
    // Deltas stay withheld until the answer (the take path below).
    let records = snapshot_records(backend);
    send_snapshot(out, my_epoch, cursor, &records)?;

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
    let mut gesture_open = false;
    let mut last_gesture_touch = std::time::Instant::now();
    let mut last_engine_build = std::time::Instant::now() - Duration::from_millis(250);
    let mut last_engine_text: Option<String> = None;
    let mut offered_dialog: Option<u64> = None;
    let mut last_rx = std::time::Instant::now();
    let mut last_units_version = shared.units.snapshot().0;

    loop {
        // Any client frame proves liveness. The client pings every
        // second at idle, so 5 s of complete silence means expiry.
        if out.is_closed() || last_rx.elapsed() > Duration::from_secs(5) {
            return Ok(());
        }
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
        if !pending.is_empty() {
            last_rx = std::time::Instant::now();
        }
        for (i, frame) in pending.iter().enumerate() {
            match frame.kind {
                KIND_PING => {
                    send(out, Frame { kind: KIND_PONG, flags: 0, seq: 0, payload: frame.payload.clone() })?;
                }
                KIND_RESYNC => {
                    let revision = remote.lock().unwrap().link_resync(link_id).unwrap_or(0);
                    let records = snapshot_records(backend);
                    send_snapshot(out, my_epoch, revision, &records)?;
                }
                KIND_SET | KIND_SET_BATCH => {
                    let gesture = parse_batch(frame).map(|b| b.gesture_id).unwrap_or(0);
                    apply_batch(out, frame, &pending[i + 1..], backend, remote, link_id, shared, &hello.instance_id, rights, mismatch)?;
                    if gesture != 0 {
                        gesture_open = true;
                        last_gesture_touch = std::time::Instant::now();
                    }
                }
                KIND_ACTION => {
                    handle_action(out, frame, backend, remote, link_id, shared, &hello.instance_id, rights, mismatch)?;
                }
                KIND_SETTINGS => {
                    handle_settings(out, frame, backend, settings, remote, endpoint, shared, rights, mismatch)?;
                }
                KIND_DIALOG_ACCEPT => {
                    handle_dialog_accept(out, frame, link_id, shared);
                }
                KIND_DIALOG_DECLINE => {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&frame.payload) {
                        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                        let mut dialog = shared.dialog.lock().unwrap();
                        if dialog.gen == id {
                            let epoch = dialog.reoffer_epoch;
                            dialog.offered.insert(link_id, (id, epoch));
                        }
                    }
                }
                KIND_DIALOG_ANSWER => {
                    handle_dialog_answer(out, frame, link_id, mismatch, shared);
                }
                _ => {}
            }
        }
        if epoch.load(Ordering::SeqCst) != my_epoch {
            let event = Event { kind: "epoch_close".into(), detail: serde_json::json!({}) };
            let _ = send(
                out,
                Frame {
                    kind: KIND_EVENT,
                    flags: 0,
                    seq: 0,
                    payload: serde_json::to_vec(&event).unwrap_or_default(),
                },
            );
            return Ok(());
        }
        // Startup mismatch offer.
        if rights.is_full() {
            if let Some(id) = offer_mismatch(out, mismatch, link_id, shared) {
                offered_dialog = Some(id);
            }
        }
        if let Some(id) = offered_dialog {
            let resolved = match mismatch.current() {
                None => true,
                Some(p) => p.applying,
            };
            if resolved {
                offered_dialog = None;
                let _ = send(
                    out,
                    Frame {
                        kind: KIND_DIALOG_CLOSED,
                        flags: 0,
                        seq: 0,
                        payload: serde_json::to_vec(&DialogClosedMsg {
                            id,
                            reason: "answered".into(),
                        })
                        .unwrap_or_default(),
                    },
                );
            }
        }
        if gesture_open && last_gesture_touch.elapsed() > Duration::from_millis(700) {
            backend.lock().unwrap().journal_close_gesture();
            gesture_open = false;
        }
        if last_engine_build.elapsed() >= Duration::from_millis(250) {
            last_engine_build = std::time::Instant::now();
            let text = shared.engine_status_text(backend, settings);
            if last_engine_text.as_deref() != Some(text.as_str()) {
                last_engine_text = Some(text.clone());
                let _ = send(
                    out,
                    Frame { kind: KIND_ENGINE_STATUS, flags: 0, seq: 0, payload: text.into_bytes() },
                );
            }
        }
        let now_pending = mismatch.is_pending();
        if mismatch_pending && !now_pending {
            // The question resolved: deliver the authoritative snapshot.
            let revision = remote.lock().unwrap().link_resync(link_id).unwrap_or(0);
            let records = snapshot_records(backend);
            let _ = send_snapshot(out, my_epoch, revision, &records);
        }
        mismatch_pending = now_pending;
        // Bind the take result in its own scope: a guard created in the
        // match scrutinee would live across every arm, and the Lost arm
        // re-locks remote (self-deadlock) and locks backend (order
        // inversion against the event drain's backend-then-remote).
        let taken = {
            remote.lock().unwrap().link_take(link_id)
        };
        match taken {
            Ok((base, revision, changed)) => {
                if std::env::var_os("TOTALCONTROL_LOG_REMOTE").is_some() && !changed.is_empty() {
                    let keys: Vec<String> =
                        changed.iter().map(|(k, _)| format!("{:02x?}", k)).collect();
                    eprintln!(
                        "link take ts_ms={} base={base} rev={revision} n={} {:?}",
                        unix_ms(),
                        changed.len(),
                        keys
                    );
                }
                if !mismatch_pending && revision != base {
                    let payload = encode_delta(my_epoch, base, revision, 0, &changed);
                    send(out, Frame { kind: KIND_DELTA, flags: 0, seq: 0, payload })?;
                }
            }
            Err(ChangesError::Lost) => {
                let revision = remote.lock().unwrap().link_resync(link_id).unwrap_or(0);
                let records = snapshot_records(backend);
                send_snapshot(out, my_epoch, revision, &records)?;
            }
            Err(ChangesError::Gone) => return Ok(()),
        }
        // Present-unit changes (hardware plugged or removed on the
        // TCS host) reach every session as one event. The picker
        // list is rebuilt from it; no reconnect is needed.
        let (units_version, units_data) = shared.units.snapshot();
        if units_version != last_units_version {
            last_units_version = units_version;
            let entry = |u: &totalcontrol_link::payload::DeviceIdentity| {
                serde_json::json!({
                    "model": u.model,
                    "serial": u.serial,
                    "mock": u.mock,
                })
            };
            let detail = serde_json::json!({
                "present": units_data.present.iter().map(entry).collect::<Vec<_>>(),
                "served": units_data.served.as_ref().map(entry),
            });
            let event = Event {
                kind: "units_changed".into(),
                detail,
            };
            let _ = send(
                out,
                Frame {
                    kind: KIND_EVENT,
                    flags: 0,
                    seq: 0,
                    payload: serde_json::to_vec(&event).unwrap_or_default(),
                },
            );
        }
        if last_meter.elapsed() >= meter_period {
            last_meter = std::time::Instant::now();
            let mut backend = backend.lock().unwrap();
            let words = backend.meters();
            let channels = meter_channels(&words);
            let post_channels = backend
                .meters_post_fx()
                .map(|words| meter_channels(&words))
                .unwrap_or_default();
            drop(backend);
            meter_seq += 1;
            let frame = MeterFrame { epoch: my_epoch, seq: meter_seq, channels, post_channels };
            send(out, Frame { kind: KIND_METERS, flags: 0, seq: 0, payload: frame.encode() })?;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// One link meter frame's channels from the device meter words:
/// the first 18 slots of each 20-slot bank (inputs, playbacks,
/// outputs), then silent FX send and return.  The words carry the
/// TotalMix sine-normalised RMS code, so the RMS level leaves the
/// normalisation behind here: the frame carries true dB, and a
/// client comparing against TotalMix would otherwise read every
/// RMS bar 3.01 dB hot.  Silence is the meter floor, never the
/// 0.0 dB a defaulted channel would report.
fn meter_channels(words: &[u32; meter::SLOTS]) -> Vec<MeterChannel> {
    let mut channels = Vec::with_capacity(56);
    for bank in 0..meter::BANKS {
        let base = bank * meter::BANK_SLOTS;
        for word in &words[base..base + 18] {
            channels.push(MeterChannel {
                rms_db: meter::rms_db(*word) - meter::SINE_NORM_DB,
                peak_db: meter::peak_db(*word),
                over: meter::over(*word),
            });
        }
    }
    let silent = MeterChannel { rms_db: meter::FLOOR_DB, peak_db: meter::FLOOR_DB, over: false };
    channels.push(silent);
    channels.push(silent);
    channels
}

fn mismatch_key(pending: &crate::mismatch::Pending) -> String {
    let mut key = pending.model.clone();
    for item in &pending.items {
        key.push('|');
        key.push_str(&item.text);
    }
    key
}

fn offer_mismatch(
    out: &Arc<OutQueue>,
    mismatch: &Arc<MismatchSlot>,
    link_id: u64,
    shared: &Shared,
) -> Option<u64> {
    let Some(pending) = mismatch.current() else { return None };
    if pending.applying {
        return None;
    }
    let key = mismatch_key(&pending);
    let show = {
        let mut dialog = shared.dialog.lock().unwrap();
        dialog.mismatch_gen = pending.generation;
        if dialog.key != key {
            dialog.key = key;
            dialog.gen += 1;
            dialog.presenter = None;
            dialog.offered.clear();
        }
        // Offer immediately: the answer is already computed, and the
        // tray (settings-socket path) and every GUI answer through the
        // same generation-guarded slot, so no grace period is needed
        // to arbitrate between them.
        let pair = (dialog.gen, dialog.reoffer_epoch);
        if dialog.presenter.is_none() && dialog.offered.get(&link_id) != Some(&pair) {
            dialog.offered.insert(link_id, pair);
            Some(dialog.gen)
        } else {
            None
        }
    };
    if let Some(id) = show {
        let _ = send(
            out,
            Frame {
                kind: KIND_DIALOG_SHOW,
                flags: 0,
                seq: 0,
                payload: serde_json::to_vec(&DialogShow {
                    id,
                    page: "mismatch".into(),
                    payload: pending.to_json(),
                })
                .unwrap_or_default(),
            },
        );
        Some(id)
    } else {
        None
    }
}

fn handle_dialog_accept(out: &Arc<OutQueue>, frame: &Frame, link_id: u64, shared: &Shared) {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&frame.payload) else { return };
    let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
    let taken = {
        let mut dialog = shared.dialog.lock().unwrap();
        if dialog.gen == id && dialog.presenter.is_none() {
            dialog.presenter = Some(link_id);
            true
        } else {
            false
        }
    };
    if taken {
        broadcast(
            &shared.writers,
            Frame {
                kind: KIND_DIALOG_CLOSED,
                flags: 0,
                seq: 0,
                payload: serde_json::to_vec(&DialogClosedMsg { id, reason: "superseded".into() })
                    .unwrap_or_default(),
            },
            Some(link_id),
        );
    } else {
        let _ = send(
            out,
            Frame {
                kind: KIND_DIALOG_CLOSED,
                flags: 0,
                seq: 0,
                payload: serde_json::to_vec(&DialogClosedMsg { id, reason: "superseded".into() })
                    .unwrap_or_default(),
            },
        );
    }
}

fn handle_dialog_answer(
    out: &Arc<OutQueue>,
    frame: &Frame,
    _link_id: u64,
    mismatch: &Arc<MismatchSlot>,
    shared: &Shared,
) {
    let Ok(answer) = serde_json::from_slice::<DialogAnswerMsg>(&frame.payload) else { return };
    // Every presented GUI may answer; the first valid answer wins and
    // closes the dialog on every other GUI. The slot's applying flag is
    // the single-winner rule; the presenter claim only directs offers.
    let is_current = {
        let dialog = shared.dialog.lock().unwrap();
        dialog.gen == answer.id
    };
    if !is_current {
        let _ = send(
            out,
            Frame {
                kind: KIND_ERROR,
                flags: 0,
                seq: 0,
                payload: b"unknown dialog instance".as_slice().to_vec(),
            },
        );
        return;
    }
    let mismatch_gen = shared.dialog.lock().unwrap().mismatch_gen;
    let Some(parsed) = crate::mismatch::Answer::parse(&answer.choice) else {
        let _ = send(
            out,
            Frame {
                kind: KIND_ERROR,
                flags: 0,
                seq: 0,
                payload: b"unknown mismatch choice".as_slice().to_vec(),
            },
        );
        return;
    };
    match mismatch.answer(parsed, mismatch_gen) {
        Ok(()) => {
            {
                let mut dialog = shared.dialog.lock().unwrap();
                dialog.presenter = None;
            }
            broadcast(
                &shared.writers,
                Frame {
                    kind: KIND_DIALOG_CLOSED,
                    flags: 0,
                    seq: 0,
                    payload: serde_json::to_vec(&DialogClosedMsg {
                        id: answer.id,
                        reason: "answered".into(),
                    })
                    .unwrap_or_default(),
                },
                None,
            );
        }
        Err(_) => {
            // Another GUI answered first: close this dialog too instead
            // of leaving it presented over a settled question.
            let _ = send(
                out,
                Frame {
                    kind: KIND_DIALOG_CLOSED,
                    flags: 0,
                    seq: 0,
                    payload: serde_json::to_vec(&DialogClosedMsg {
                        id: answer.id,
                        reason: "answered".into(),
                    })
                    .unwrap_or_default(),
                },
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_batch(
    out: &Arc<OutQueue>,
    frame: &Frame,
    later: &[Frame],
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    link_id: u64,
    shared: &Shared,
    instance_id: &str,
    rights: &Rights,
    mismatch: &Arc<MismatchSlot>,
) -> Result<(), String> {
    let Some(batch) = parse_batch(frame) else {
        return Ok(());
    };
    let current_revision = remote.lock().unwrap().current_index();
    let cached = {
        shared.dedupe.lock().unwrap().get(instance_id, batch.request_id)
    };
    if let Some((ack, _)) = cached {
        write_ack(out, &ack)?;
        return Ok(());
    }
    if mismatch.is_pending() {
        let ack = Ack {
            request_id: batch.request_id,
            outcome: AckOutcome::Refused,
            revision: current_revision,
            reason: Some("startup question pending".into()),
            applied: None,
            failed: None,
        };
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
    }
    if !rights.is_full()
        && (matches!(rights, Rights::ViewOnly)
            || batch.records.iter().any(|r| !record_allowed(r, rights)))
    {
        let ack = Ack {
            request_id: batch.request_id,
            outcome: AckOutcome::Refused,
            revision: current_revision,
            reason: Some("outside scope".into()),
            applied: None,
            failed: None,
        };
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
    }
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
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
    }
    if batch.records.iter().any(|(k, _)| !key_parity_ok(k)) {
        let ack = Ack {
            request_id: batch.request_id,
            outcome: AckOutcome::Refused,
            revision: current_revision,
            reason: Some("invalid address".into()),
            applied: None,
            failed: None,
        };
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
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
    shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
    write_ack(out, &ack)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_action(
    out: &Arc<OutQueue>,
    frame: &Frame,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    link_id: u64,
    shared: &Shared,
    instance_id: &str,
    rights: &Rights,
    mismatch: &Arc<MismatchSlot>,
) -> Result<(), String> {
    let Ok(request) = serde_json::from_slice::<ActionRequest>(&frame.payload) else {
        return Ok(());
    };
    let cached = {
        shared.dedupe.lock().unwrap().get(instance_id, request.request_id)
    };
    if let Some((ack, result)) = cached {
        write_ack(out, &ack)?;
        if let Some(result) = &result {
            write_result(out, result)?;
        }
        return Ok(());
    }
    if mismatch.is_pending() && request.name != "export_scene" {
        let ack = Ack {
            request_id: request.request_id,
            outcome: AckOutcome::Refused,
            revision: remote.lock().unwrap().current_index(),
            reason: Some("startup question pending".into()),
            applied: None,
            failed: None,
        };
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
    }
    if !rights.allows_action(&request.name) {
        let ack = Ack {
            request_id: request.request_id,
            outcome: AckOutcome::Refused,
            revision: remote.lock().unwrap().current_index(),
            reason: Some("outside scope".into()),
            applied: None,
            failed: None,
        };
        shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), None);
        write_ack(out, &ack)?;
        return Ok(());
    }
    let (outcome, reason, applied, failed, result) =
        dispatch_action(&request, backend, remote, crate::remote_session::OriginTag::Link(link_id), &shared.engine, &shared.switch);
    let ack = Ack {
        request_id: request.request_id,
        outcome,
        revision: remote.lock().unwrap().current_index(),
        reason,
        applied,
        failed,
    };
    shared.dedupe.lock().unwrap().put(instance_id, ack.clone(), result.clone());
    write_ack(out, &ack)?;
    if let Some(result) = &result {
        write_result(out, result)?;
    }
    Ok(())
}

fn write_result(out: &Arc<OutQueue>, result: &ActionResult) -> Result<(), String> {
    send(
        out,
        Frame {
            kind: KIND_ACTION_RESULT,
            flags: 0,
            seq: 0,
            payload: serde_json::to_vec(result).map_err(|e| e.to_string())?,
        },
    )
}
fn block5_key(property: u8, third: u8) -> Key {
    [property, 0x00, 0x00, third]
}


#[allow(clippy::too_many_arguments)]

pub(crate) fn dispatch_action(
    request: &ActionRequest,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    origin: crate::remote_session::OriginTag,
    engine: &EngineShared,
    switch: &crate::settings::SwitchFn,
) -> (AckOutcome, Option<String>, Option<u64>, Option<u64>, Option<ActionResult>) {
    let applied_records = |changed: Vec<Record>, direct: Vec<Key>| {
        remote.lock().unwrap().record_apply_tagged(&changed, origin, &direct);
    };
    let apply_set = |records: Vec<Record>| -> (AckOutcome, Option<String>, Option<u64>, Option<u64>, Option<ActionResult>) {
        let (changed, direct) = {
            let mut guard = backend.lock().unwrap();
            // An action's record set is one discrete change: it
            // opens its own journal entry.
            guard.journal_begin(0, None);
            let direct: Vec<Key> = records.iter().map(|(k, _)| guard.resolve(*k)).collect();
            (guard.apply_client(&records), direct)
        };
        applied_records(changed, direct);
        (AckOutcome::Applied, None, None, None, None)
    };
    let num = |key: &str| request.params.get(key).and_then(|v| v.as_i64());
    let text = |key: &str| request.params.get(key).and_then(|v| v.as_str()).unwrap_or("");
    match request.name.as_str() {
        "switch_unit" => {
            // The served unit changes for every client at once. This
            // blocks for the open; the epoch bump inside the switch
            // closes this session too, and the Ack may never arrive.
            // The client reconnects and resyncs either way.
            let mock = request
                .params
                .get("mock")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || text("model") == "mock";
            let result = if mock {
                switch("mock", None)
            } else {
                let serial = text("serial");
                switch(
                    text("model"),
                    (!serial.is_empty()).then_some(serial),
                )
            };
            match result {
                Ok(()) => (AckOutcome::Applied, None, None, None, None),
                Err(error) => (AckOutcome::Refused, Some(error), None, None, None),
            }
        }
        // Every dispatch arm binds its backend result in a short scope
        // and drops the backend guard before recording under remote:
        // a scrutinee guard would hold backend across remote.lock().
        "undo" => {
            let result = {
                backend.lock().unwrap().undo_journal()
            };
            match result {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "redo" => {
            let result = {
                backend.lock().unwrap().redo_journal()
            };
            match result {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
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
            Some(slot) => {
                // Per-recall load flags: GUI-local preferences sent
                // as parameters of this recall only. Absent params
                // (a Remote recall) default Record/Play and Groups
                // off, Room EQ on and Do not load off. TCS stores
                // nothing; the recall consumes the flags.
                let load_rec_play = request
                    .params
                    .get("load_rec_play_with_snapshot")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let load_groups = request
                    .params
                    .get("load_groups_with_snapshot")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let load_room_eq = request
                    .params
                    .get("load_room_eq_with_snapshot")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let do_not_load = request
                    .params
                    .get("snapshot_do_not_load")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .min(3) as u8;
                backend.lock().unwrap().set_snapshot_recall_flags(
                    load_rec_play,
                    load_groups,
                    load_room_eq,
                    do_not_load,
                );
                apply_set(vec![(block5_key(0x08, 0x50), totalcontrol_link::record::f32_value(slot as f32))])
            }
            None => (AckOutcome::Refused, Some("snapshot_recall needs slot".into()), None, None, None),
        },
        "layout_recall" => match num("slot") {
            Some(slot) => apply_set(vec![(block5_key(0x0f, 0xd0), totalcontrol_link::record::f32_value(slot as f32))]),
            None => (AckOutcome::Refused, Some("layout_recall needs slot".into()), None, None, None),
        },
        "layout_store" => match num("slot") {
            Some(slot) => {
                // A TC GUI store names its collapsed set explicitly; the
                // server establishes that hide state first, then stores.
                let hidden: Option<Vec<(u8, u16)>> = request
                    .params
                    .get("hidden")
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
                    });
                match hidden {
                    Some(hidden) => {
                        let result = {
                            backend.lock().unwrap().layout_store_with_hide(slot as u8, &hidden)
                        };
                        match result {
                            Ok(changed) => {
                                applied_records(changed, Vec::new());
                                (AckOutcome::Applied, None, None, None, None)
                            }
                            Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
                        }
                    }
                    None => apply_set(vec![(block5_key(0x0e, 0x50), totalcontrol_link::record::f32_value(slot as f32))]),
                }
            }
            None => (AckOutcome::Refused, Some("layout_store needs slot".into()), None, None, None),
        },
        "group_set_global" => {
            let on = request.params.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            let members: Vec<(u8, u16, i32)> = request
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
                                a.get(2).and_then(|v| v.as_i64()).unwrap_or(-1) as i32,
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let dest = request
                .params
                .get("dest")
                .and_then(|v| v.as_i64())
                .filter(|d| *d >= 0)
                .map(|d| d as usize);
            let result = {
                backend
                    .lock()
                    .unwrap()
                    .set_global_fader_group(&members, on, dest)
            };
            match result {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "preset_clear" => {
            // A preset Reset forgets the channel's remembered picks
            // in one family (both lists).  TCS-state law: the backend
            // records the clear, so every GUI drops the highlight.
            let family = num("family").unwrap_or(0) as u8;
            let group = num("group").unwrap_or(0) as u8;
            let channel = num("channel").unwrap_or(0) as usize;
            backend
                .lock()
                .unwrap()
                .clear_preset_selection(family, group, channel);
            (AckOutcome::Applied, None, None, None, None)
        }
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
            // The served block-3 keys carry the parity group bit
            // (`block3_key`); a plain channel key for block 3 always
            // has even parity and the backend drops it silently.
            let key = crate::serialize::block3_key(base + num("slot").unwrap_or(0) as u16);
            apply_set(vec![(key, totalcontrol_link::record::f32_value(if on { 1.0 } else { 0.0 }))])
        }
        "pfl_cancel" => {
            // The PFL master cancels the active PFL (measured in
            // TotalMix: it does not restore it on a second press).
            // One TCS transition: every active PFL clears in a single
            // batch, so the cancel is one journal entry and every
            // client adopts one transition.
            let records = backend.lock().unwrap().pfl_cancel_records();
            apply_set(records)
        }
        "global_master" => {
            // The Mute/Solo Global masters are block-3 flags 0x0001/0x0002.
            // The set routes through the same monitor write every origin
            // uses; the backend suspends or re-applies the automatic set.
            let property = match text("kind") {
                "mute" => 0x0001u16,
                "solo" => 0x0002,
                _ => return (AckOutcome::Refused, Some("unknown global master".into()), None, None, None),
            };
            let on = request.params.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            let key = crate::serialize::block3_key(property);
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
            let dest = request
                .params
                .get("dest")
                .and_then(|v| v.as_i64())
                .filter(|d| *d >= 0)
                .map(|d| d as usize);
            let all_destinations = request
                .params
                .get("all_destinations")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let result = {
                backend.lock().unwrap().group_set_members(
                    text("kind"),
                    slot,
                    &members,
                    dest,
                    all_destinations,
                )
            };
            match result {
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
            let result = {
                backend.lock().unwrap().set_trim_value(block, index, db)
            };
            match result {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "set_recall_amount" => {
            let db = request.params.get("db").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let result = {
                backend.lock().unwrap().set_recall_amount(db)
            };
            match result {
                Ok(changed) => {
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "audio_setting" => {
            let change = request.params.get("change").cloned().unwrap_or(serde_json::Value::Null);
            // Apply, then broadcast the blob diff like apply_set: an
            // audio change must reach every other client exactly.
            let mut guard = backend.lock().unwrap();
            let before: BTreeMap<Key, crate::record::Value> =
                decode_records(&guard.blob()).into_iter().collect();
            match guard.apply_audio(&change) {
                Ok(_) => {
                    let after: BTreeMap<Key, crate::record::Value> =
                        decode_records(&guard.blob()).into_iter().collect();
                    let changed: Vec<Record> = after
                        .iter()
                        .filter(|(k, v)| before.get(*k) != Some(*v))
                        .map(|(k, v)| (*k, *v))
                        .collect();
                    drop(guard);
                    applied_records(changed, Vec::new());
                    (AckOutcome::Applied, None, None, None, None)
                }
                Err(e) => (AckOutcome::Refused, Some(e), None, None, None),
            }
        }
        "apply_scene" => {
            let document = text("document");
            let result = {
                backend.lock().unwrap().apply_scene(document.as_bytes())
            };
            match result {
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
            let result = {
                backend.lock().unwrap().load_live_state(&bytes)
            };
            match result {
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
        "engine_force_rate" => {
            let rate = num("rate").unwrap_or(0) as u32;
            engine.send_intent(crate::audio_path_service::Intent::ForceRate(rate));
            (AckOutcome::Applied, None, None, None, None)
        }
        "engine_force_quantum" => {
            let quantum = num("quantum").unwrap_or(0) as u32;
            engine.send_intent(crate::audio_path_service::Intent::ForceQuantum(quantum));
            (AckOutcome::Applied, None, None, None, None)
        }
        "engine_sched_policy" => {
            let policy = totalcontrol_core::pw_clock::SchedPolicy {
                disable_tsched: request.params.get("disable_tsched").and_then(|v| v.as_bool()).unwrap_or(false),
                headroom: num("headroom").unwrap_or(0) as u32,
                start_delay: num("start_delay").unwrap_or(0) as u32,
                period_num: num("period_num").unwrap_or(0) as u32,
                period_size: num("period_size").unwrap_or(0) as u32,
            };
            engine.send_intent(crate::audio_path_service::Intent::SetSchedPolicy(policy));
            (AckOutcome::Applied, None, None, None, None)
        }
        "engine_reprepare" => {
            engine.send_intent(crate::audio_path_service::Intent::Reprepare);
            (AckOutcome::Applied, None, None, None, None)
        }
        "engine_sink_unity" => {
            engine.send_intent(crate::audio_path_service::Intent::SetSinkUnity);
            (AckOutcome::Applied, None, None, None, None)
        }
        "engine_release" => {
            engine.send_intent(crate::audio_path_service::Intent::Release);
            (AckOutcome::Applied, None, None, None, None)
        }
        "set_surround" => {
            let on = request.params.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            let mut guard = backend.lock().unwrap();
            let before: BTreeMap<Key, crate::record::Value> =
                decode_records(&guard.blob()).into_iter().collect();
            guard.set_surround_51(on);
            let after: BTreeMap<Key, crate::record::Value> =
                decode_records(&guard.blob()).into_iter().collect();
            let changed: Vec<Record> = after
                .iter()
                .filter(|(k, v)| before.get(*k) != Some(*v))
                .map(|(k, v)| (*k, *v))
                .collect();
            drop(guard);
            applied_records(changed, Vec::new());
            (AckOutcome::Applied, None, None, None, None)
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


const AUDIO_DEVICE_KEYS: &[&str] = &[
    "clock_source",
    "sample_rate",
    "pitch_percent",
    "line_in_ref",
    "line_in_ref_58",
    "line_out_ref",
    "phones_ref",
    "width",
    "an12",
    "input_link",
    "eq_for_record",
    "optical_out_spdif",
    "optical1_spdif",
    "optical2_format",
    "word_clock_termination",
    "standalone_midi",
    "word_clock_single_speed",
    "spdif_professional",
];

#[allow(clippy::too_many_arguments)]
fn handle_settings(
    out: &Arc<OutQueue>,
    frame: &Frame,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &Arc<Mutex<TcsSettings>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    endpoint: &str,
    shared: &Shared,
    rights: &Rights,
    mismatch: &Arc<MismatchSlot>,
) -> Result<(), String> {
    let Ok(request) = serde_json::from_slice::<SettingsRequest>(&frame.payload) else {
        return Ok(());
    };
    let page = request.page.clone();
    let mut errors: Vec<String> = Vec::new();
    let mut ok = true;
    if !rights.is_full() {
        let result = SettingsResult {
            request_id: request.request_id,
            op: request.op.clone(),
            page: page.clone(),
            ok: false,
            revision: 0,
            data: None,
            errors: vec!["outside scope".into()],
        };
        return send(
            out,
            Frame {
                kind: KIND_SETTINGS_RESULT,
                flags: 0,
                seq: 0,
                payload: serde_json::to_vec(&result).map_err(|e| e.to_string())?,
            },
        );
    }
    if request.op == "set" && mismatch.is_pending() {
        let result = SettingsResult {
            request_id: request.request_id,
            op: request.op.clone(),
            page: page.clone(),
            ok: false,
            revision: 0,
            data: None,
            errors: vec!["startup question pending".into()],
        };
        return send(
            out,
            Frame {
                kind: KIND_SETTINGS_RESULT,
                flags: 0,
                seq: 0,
                payload: serde_json::to_vec(&result).map_err(|e| e.to_string())?,
            },
        );
    }
    if request.op == "set" {
        let change = request.change.clone().unwrap_or(serde_json::Value::Null);
        match apply_settings_page(&page, &change, backend, settings, remote, endpoint) {
            Ok(()) => {
                if page == "remote_clients" && change.get("users").is_some() {
                    close_authenticated_sessions(&shared.writers);
                }
                let revision = {
                    let mut revs = shared.page_revisions.lock().unwrap();
                    let entry = revs.entry(page.clone()).or_insert(0);
                    *entry += 1;
                    *entry
                };
                broadcast(
                    &shared.writers,
                    Frame {
                        kind: KIND_EVENT,
                        flags: 0,
                        seq: 0,
                        payload: serde_json::to_vec(&Event {
                            kind: "settings_changed".into(),
                            detail: serde_json::json!({ "page": page, "revision": revision }),
                        })
                        .unwrap_or_default(),
                    },
                    None,
                );
            }
            Err(e) => {
                ok = false;
                errors.push(e);
            }
        }
    } else if request.op != "get" {
        ok = false;
        errors.push(format!("unknown settings op {}", request.op));
    }
    let revision = shared
        .page_revisions
        .lock()
        .unwrap()
        .get(&page)
        .copied()
        .unwrap_or(0);
    let data = if ok {
        Some(settings_page_data(
            &page,
            backend,
            settings,
            remote,
            endpoint,
            Some(shared),
        ))
    } else {
        None
    };
    let result = SettingsResult {
        request_id: request.request_id,
        op: request.op.clone(),
        page: page.clone(),
        ok,
        revision,
        data,
        errors,
    };
    send(
        out,
        Frame {
            kind: KIND_SETTINGS_RESULT,
            flags: 0,
            seq: 0,
            payload: serde_json::to_vec(&result).map_err(|e| e.to_string())?,
        },
    )
}

/// Assignment value keys of the `arc` page (CLIENT-SPEC §9.1.5).
const ARC_ASSIGNMENT_KEYS: [&str; 5] = [
    "encoder_function",
    "usage",
    "sys_ex_only",
    "assignments_device",
    "assignments_pc",
];

/// Button value keys of the ARC menu, per tab.
const ARC_BUTTON_KEYS: [&str; 4] = [
    "arc_all_off_device",
    "arc_default_device",
    "arc_all_off_pc",
    "arc_default_pc",
];

fn arc_menu_and_defaults(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
) -> (serde_json::Value, serde_json::Value) {
    let profile = {
        let guard = backend.lock().unwrap();
        guard
            .arc_profile_id()
            .map(|id| (totalcontrol_core::profiles::profile(id), guard.arc_generation()))
    };
    match profile {
        Some((profile, generation)) => totalcontrol_core::menu::arc_menu(profile, generation),
        // No unit served: the ungated superset, so the dialog stays
        // available offline. Writes store under the empty unit key
        // and the first served unit adopts them (push_arc_assignments).
        None => totalcontrol_core::menu::arc_menu_ungated(),
    }
}

/// The served unit's capability mask, when a unit is served.
/// Assignment parsing falls back to the mask-aware fresh defaults
/// for missing rows. Stored rows are unaffected.
fn arc_assignment_mask(backend: &Arc<Mutex<Box<dyn Backend>>>) -> Option<u32> {
    let guard = backend.lock().unwrap();
    guard.arc_profile_id().map(|id| {
        totalcontrol_core::menu::arc_command_mask(id, guard.arc_generation())
    })
}

/// The served unit's stored assignment values over the defaults, so
/// every bound key is present in the page get (§9.1).
fn arc_stored_values(
    settings: &TcsSettings,
    unit_key: &str,
    defaults: &serde_json::Value,
) -> serde_json::Value {
    let mut values = defaults.clone();
    // Offline assignments (stored under the empty key while no unit
    // was served) show until the first served unit adopts them.
    let stored = settings
        .extra
        .get("arc_by_unit")
        .and_then(|by_unit| by_unit.get(unit_key).or_else(|| by_unit.get("")));
    if let Some(stored) = stored.and_then(|v| v.as_object()) {
        if let Some(object) = values.as_object_mut() {
            for (key, value) in stored {
                object.insert(key.clone(), value.clone());
            }
        }
    }
    values
}

/// Push the served unit's stored ARC assignments into the device
/// executor. Called when a unit is served and after an accepted
/// assignment write.
pub fn push_arc_assignments(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &Arc<Mutex<TcsSettings>>,
) {
    let key = served_unit_key(backend);
    if key.is_empty() {
        return;
    }
    let stored = {
        let mut state = settings.lock().unwrap();
        // Adoption: assignments made while no unit was served (empty
        // key) become this unit's assignments on first service.
        let adopt = {
            let by_unit = state.extra.get("arc_by_unit");
            by_unit
                .and_then(|by_unit| by_unit.get(&key))
                .is_none()
                .then(|| by_unit.and_then(|by_unit| by_unit.get("")).cloned())
                .flatten()
        };
        if let Some(offline) = adopt {
            state.extra["arc_by_unit"][&key] = offline;
            let _ = state.save();
        }
        state
            .extra
            .get("arc_by_unit")
            .and_then(|by_unit| by_unit.get(&key))
            .cloned()
            .unwrap_or(serde_json::json!({}))
    };
    let mask = arc_assignment_mask(backend);
    let config =
        totalcontrol_core::menu::arc_assignments_from_values_masked(&stored, mask);
    backend.lock().unwrap().set_arc_assignments(&config);
}

fn collect_assignment_modes(node: &serde_json::Value, modes: &mut HashMap<String, String>) {
    if let Some(array) = node.as_array() {
        for item in array {
            collect_assignment_modes(item, modes);
        }
        return;
    }
    if node.get("element").and_then(|v| v.as_str()) == Some("assignment_row") {
        if let Some(command_value) = node.get("command_value").and_then(|v| v.as_str()) {
            if let Some(first) = node
                .get("mode_choices")
                .and_then(|choices| choices.as_array())
                .and_then(|choices| choices.first())
                .and_then(|choice| choice.get("value"))
                .and_then(|v| v.as_str())
            {
                modes.insert(command_value.to_string(), first.to_string());
            }
        }
        return;
    }
    if let Some(object) = node.as_object() {
        for value in object.values() {
            collect_assignment_modes(value, modes);
        }
    }
}

/// Apply the menu buttons of one accepted set to the candidate
/// values: All Off sets every row of the tab to the no-function
/// command, Default restores the tab's bank defaults.
fn apply_arc_buttons(
    menu: &serde_json::Value,
    defaults: &serde_json::Value,
    candidate: &mut serde_json::Value,
    triggers: &[String],
) {
    let mut modes: HashMap<String, String> = HashMap::new();
    collect_assignment_modes(menu, &mut modes);
    for trigger in triggers {
        let (assignments_key, all_off) = if trigger.ends_with("_device") {
            ("assignments_device", trigger.starts_with("arc_all_off"))
        } else {
            ("assignments_pc", trigger.starts_with("arc_all_off"))
        };
        if all_off {
            if let Some(rows) = candidate
                .get_mut(assignments_key)
                .and_then(|v| v.as_object_mut())
            {
                for (row_key, row) in rows.iter_mut() {
                    let path = format!("{assignments_key}.{row_key}.command");
                    if let Some(command) = row.get_mut("command") {
                        *command = serde_json::json!("-1");
                    }
                    let mode_path = format!("{assignments_key}.{row_key}");
                    if let Some(mode) = row.get_mut("mode") {
                        if let Some(first) = modes.get(&format!("{mode_path}.command")) {
                            *mode = serde_json::json!(first);
                        }
                    }
                }
            }
        } else if let Some(default_rows) = defaults.get(assignments_key).cloned() {
            // The device tab's Default resets every device row and
            // the encoder function (TMFX handler 1401212fa); the PC
            // tab's Default resets the PC rows only.
            if trigger == "arc_default_device" {
                if let Some(encoder) = defaults.get("encoder_function").cloned() {
                    candidate["encoder_function"] = encoder;
                }
            }
            candidate[assignments_key] = default_rows;
        }
    }
}

fn merge_arc_assignment(
    candidate: &mut serde_json::Value,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), String> {
    if key == "assignments_device" || key == "assignments_pc" {
        let incoming = value
            .as_object()
            .ok_or_else(|| format!("arc {key} must be an object"))?;
        let rows = candidate
            .get_mut(key)
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| format!("arc {key} has no stored rows"))?;
        for (row_key, row_value) in incoming {
            match (rows.get_mut(row_key), row_value.as_object()) {
                (Some(existing), Some(fields)) => {
                    let existing = existing
                        .as_object_mut()
                        .ok_or_else(|| format!("arc {key}.{row_key} must be an object"))?;
                    for (field, field_value) in fields {
                        existing.insert(field.clone(), field_value.clone());
                    }
                }
                _ => {
                    rows.insert(row_key.clone(), row_value.clone());
                }
            }
        }
        Ok(())
    } else {
        candidate[key] = value.clone();
        Ok(())
    }
}

/// This host's IP address and host name, computed on the TCS host.
/// Settings pages serve it as `our_ip` so every GUI names the TCS
/// host the address a client should use, never its own host address
/// and never the bind string.
fn served_our_ip() -> String {
    let ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            socket.local_addr()
        })
        .map(|address| address.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into());
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        ip
    } else {
        format!("{ip} ({name})")
    }
}

pub(crate) fn settings_page_data(
    page: &str,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &Arc<Mutex<TcsSettings>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    endpoint: &str,
    shared: Option<&Shared>,
) -> serde_json::Value {
    match page {
        "audio_device" => backend
            .lock()
            .unwrap()
            .audio_snapshot()
            .unwrap_or(serde_json::json!({})),
        "audio_engine" => {
            let s = settings.lock().unwrap();
            serde_json::json!({
                "desired_rate": s.desired_rate(),
                "desired_quantum": s.desired_quantum(),
                "source_rate_lock": s.source_rate_lock(),
            })
        }
        "startup" => {
            let s = settings.lock().unwrap();
            let key = served_unit_key(backend);
            serde_json::json!({
                "policy": s.policy(&key).as_str(),
                "ovr_samples": s.ovr_samples(),
                "audio_performance": s.extra.get("audio_performance").cloned().unwrap_or(serde_json::json!(false)),
                "audio_perf_max_sleep_us": s.extra.get("audio_perf_max_sleep_us").cloned().unwrap_or(serde_json::json!(10)),
            })
        }
        "osc" => {
            let s = settings.lock().unwrap();
            let get = |k: &str, dflt: serde_json::Value| {
                s.extra.get(k).cloned().unwrap_or(dflt)
            };
            serde_json::json!({
                "enabled": get("osc_enabled", serde_json::json!(false)),
                "mode": get("osc_mode", serde_json::json!("classic")),
                "recv_port": get("osc_recv_port", serde_json::json!(7001)),
                "send_port": get("osc_send_port", serde_json::json!(9001)),
                "send_host": get("osc_send_host", serde_json::json!("127.0.0.1")),
                "our_ip": served_our_ip(),
            })
        }
        "midi" => {
            let mut page = {
                let s = settings.lock().unwrap();
                s.extra.get("midi").cloned().unwrap_or_else(|| {
                    serde_json::json!({
                        "enabled": false,
                        "show_log": false,
                        "devices": {},
                        "values": {},
                        "assignments": {},
                    })
                })
            };
            // The served unit's ALSA card id on the TCS host. A GUI
            // matches its locally discovered ports against this id;
            // its own mock topology id never names a real card.
            if let Some(card_id) = crate::settings::served_card_id(backend) {
                page["card_id"] = serde_json::json!(card_id);
            }
            page
        }
        "arc" => {
            let s = settings.lock().unwrap();
            let mut page = s
                .extra
                .get("arc")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            for (key, value) in [
                ("enabled", serde_json::json!(false)),
                ("device_key", serde_json::json!("")),
                ("options", serde_json::json!({})),
            ] {
                page.entry(key.to_string()).or_insert(value);
            }
            let (menu, defaults) = arc_menu_and_defaults(backend);
            let key = served_unit_key(backend);
            let values = arc_stored_values(&s, &key, &defaults);
            if let Some(values) = values.as_object() {
                for (k, v) in values {
                    page.insert(k.clone(), v.clone());
                }
            }
            page.insert("menu".to_string(), menu);
            serde_json::Value::Object(page)
        }
        "remote_clients" => {
            let (host, port) = match endpoint.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse::<u32>().unwrap_or(7009)),
                None => (endpoint.to_string(), 7009),
            };
            let (remote_enabled, user_management_enabled, users, stored_port) = {
                let s = settings.lock().unwrap();
                (
                    s.remote_enabled(),
                    s.user_management_enabled(),
                    s.public_users(),
                    s.remote_port(),
                )
            };
            let submixes: Vec<serde_json::Value> = backend
                .lock()
                .unwrap()
                .submix_names()
                .into_iter()
                .map(|(pair, name)| serde_json::json!({ "pair": pair, "name": name }))
                .collect();
            serde_json::json!({
                "remote_host": host,
                "our_ip": served_our_ip(),
                "remote_port": port,
                "stored_remote_port": stored_port,
                "link_port": 7011,
                "remote_enabled": remote_enabled,
                "user_management_enabled": user_management_enabled,
                "submixes": submixes,
                "remote_clients": remote.lock().unwrap().client_ips().iter().map(|ip| ip.to_string()).collect::<Vec<_>>(),
                "link_sessions": shared.map(|shared| shared.writers.lock().unwrap().len()).unwrap_or(0),
                "users": users,
            })
        }
        _ => serde_json::json!({}),
    }
}

pub(crate) fn apply_settings_page(
    page: &str,
    change: &serde_json::Value,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    settings: &Arc<Mutex<TcsSettings>>,
    remote: &Arc<Mutex<RemoteSessions>>,
    _endpoint: &str,
) -> Result<(), String> {
    let obj = change
        .as_object()
        .ok_or_else(|| "settings change must be an object".to_string())?;
    match page {
        "audio_device" => {
            for key in obj.keys() {
                if !AUDIO_DEVICE_KEYS.contains(&key.as_str()) {
                    return Err(format!("unknown audio device setting {key}"));
                }
            }
            backend
                .lock()
                .unwrap()
                .apply_audio(change)
                .map(|_| ())
        }
        "audio_engine" => {
            crate::settings::apply_engine_change(backend, settings, change)
        }
        "startup" => {
            let mut state = settings.lock().unwrap();
            let key = served_unit_key(backend);
            let parse_policy = |value: &serde_json::Value| match value.as_str() {
                // `device` is the retired persisted policy; a legacy
                // client asking for it gets `ask`.
                Some("ask") | Some("device") => {
                    Ok(crate::tcs_settings::StartupSync::Ask)
                }
                Some("totalcontrol") => Ok(crate::tcs_settings::StartupSync::TotalControl),
                _ => Err("policy must be ask or totalcontrol".to_string()),
            };
            if let Some(policy) = obj.get("policy") {
                let policy = parse_policy(policy)?;
                state.set_policy(&key, policy);
            }
            if let Some(ovr) = obj.get("ovr_samples") {
                let ovr = ovr.as_u64().ok_or("ovr_samples must be a number")?;
                if !(1..=15).contains(&ovr) {
                    return Err("ovr_samples must be 1..15".into());
                }
                state.set_ovr_samples(ovr as u32);
            }
            if let Some(v) = obj.get("audio_performance") {
                state.extra.insert("audio_performance".into(), v.clone());
            }
            if let Some(v) = obj.get("audio_perf_max_sleep_us") {
                state.extra.insert("audio_perf_max_sleep_us".into(), v.clone());
            }
            state.save().map_err(|e| e.to_string())
        }
        "osc" => {
            let mut state = settings.lock().unwrap();
            for (key, value) in obj {
                let stored = match key.as_str() {
                    "enabled" => "osc_enabled",
                    "mode" => "osc_mode",
                    "recv_port" => "osc_recv_port",
                    "send_port" => "osc_send_port",
                    "send_host" => "osc_send_host",
                    other => return Err(format!("unknown osc setting {other}")),
                };
                state.extra.insert(stored.into(), value.clone());
            }
            state.save().map_err(|e| e.to_string())
        }
        "visibility" => {
            // The Channel Layout dialog's per-channel masks,
            // published by a linked GUI: `entries` is a list of
            // [block, channel, mask]. The document lives in
            // TCS-state (the backend field), not in settings.
            let entries = obj
                .get("entries")
                .and_then(|v| v.as_array())
                .ok_or("visibility entries must be a list")?;
            let mut parsed: Vec<(u8, usize, u16)> = Vec::with_capacity(entries.len());
            for entry in entries {
                let a = entry
                    .as_array()
                    .ok_or("visibility entry must be a list")?;
                let num = |i: usize| -> Result<u64, String> {
                    a.get(i)
                        .and_then(|v| v.as_u64())
                        .ok_or_else(|| "visibility entry must hold numbers".to_string())
                };
                let block = num(0)?;
                let channel = num(1)?;
                let mask = num(2)?;
                if block > 2 || mask > 0xffff {
                    return Err("visibility entry out of range".into());
                }
                parsed.push((block as u8, channel as usize, mask as u16));
            }
            backend.lock().unwrap().set_channel_visibility(&parsed);
            Ok(())
        }
        "midi" => {
            for key in ["enabled", "show_log", "devices", "values", "assignments"] {
                if let Some(v) = obj.get(key) {
                    let valid = match key {
                        "enabled" | "show_log" => v.is_boolean(),
                        _ => v.is_object(),
                    };
                    if !valid {
                        return Err(format!("midi {key} has the wrong type"));
                    }
                }
            }
            let mut state = settings.lock().unwrap();
            let existing = state
                .extra
                .get("midi")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let mut merged = existing;
            for (k, v) in obj {
                merged.insert(k.clone(), v.clone());
            }
            state.extra.insert("midi".into(), serde_json::Value::Object(merged));
            state.save().map_err(|e| e.to_string())
        }
        "arc" => {
            for key in obj.keys() {
                let known = matches!(key.as_str(), "enabled" | "device_key" | "options")
                    || ARC_ASSIGNMENT_KEYS.contains(&key.as_str())
                    || ARC_BUTTON_KEYS.contains(&key.as_str());
                if key == "menu" {
                    return Err("arc menu is read-only".into());
                }
                if !known {
                    return Err(format!("unknown arc setting {key}"));
                }
            }
            let mut triggers: Vec<String> = Vec::new();
            for key in ARC_BUTTON_KEYS {
                if let Some(value) = obj.get(key) {
                    if value.as_bool() != Some(true) {
                        return Err(format!("arc {key} must be true"));
                    }
                    triggers.push(key.to_string());
                }
            }
            let has_assignments = !triggers.is_empty()
                || ARC_ASSIGNMENT_KEYS
                    .iter()
                    .any(|key| obj.contains_key(*key));
            let menu_and_defaults = if has_assignments {
                Some(arc_menu_and_defaults(backend))
            } else {
                None
            };
            let unit_key = if has_assignments {
                served_unit_key(backend)
            } else {
                String::new()
            };
            let stored_after: Option<serde_json::Value> = {
                let mut state = settings.lock().unwrap();
                let mut merged = state
                    .extra
                    .get("arc")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                for key in ["enabled", "device_key", "options"] {
                    if let Some(value) = obj.get(key) {
                        merged.insert(key.to_string(), value.clone());
                    }
                }
                let mut stored_after = None;
                if let Some((menu, defaults)) = &menu_and_defaults {
                    let current = arc_stored_values(&state, &unit_key, defaults);
                    let mut candidate = current.clone();
                    for key in ARC_ASSIGNMENT_KEYS {
                        if let Some(value) = obj.get(key) {
                            merge_arc_assignment(&mut candidate, key, value)?;
                        }
                    }
                    let mut validation = candidate.clone();
                    for trigger in &triggers {
                        validation[trigger] = serde_json::json!(true);
                    }
                    apply_arc_buttons(menu, defaults, &mut validation, &triggers);
                    let invalid =
                        totalcontrol_core::menu::validate_menu_values(
                            menu,
                            &validation,
                            Some(&current),
                        );
                    if !invalid.is_empty() {
                        return Err(format!(
                            "invalid arc settings: {}",
                            invalid.join(", ")
                        ));
                    }
                    let mut stored = serde_json::Map::new();
                    for key in ARC_ASSIGNMENT_KEYS {
                        if let Some(value) = validation.get(key) {
                            stored.insert(key.to_string(), value.clone());
                        }
                    }
                    let stored = serde_json::Value::Object(stored);
                    let by_unit = state
                        .extra
                        .entry("arc_by_unit".to_string())
                        .or_insert_with(|| serde_json::json!({}));
                    by_unit[&unit_key] = stored.clone();
                    stored_after = Some(stored);
                }
                state.extra.insert("arc".into(), serde_json::Value::Object(merged));
                state.save().map_err(|e| e.to_string())?;
                stored_after
            };
            if let Some(stored) = stored_after {
                let mask = arc_assignment_mask(&backend);
                let config = totalcontrol_core::menu::arc_assignments_from_values_masked(
                    &stored,
                    mask,
                );
                backend.lock().unwrap().set_arc_assignments(&config);
            }
            Ok(())
        }
        "remote_clients" => {
            let mut drop_sessions = false;
            {
                let mut state = settings.lock().unwrap();
                if let Some(users) = obj.get("users") {
                    let arr = users
                        .as_array()
                        .ok_or("users must be a list")?;
                    state.replace_users(arr)?;
                }
                if let Some(port) = obj.get("remote_port") {
                    let port = port
                        .as_u64()
                        .ok_or("remote_port must be a number")?;
                    if !(1..=65535).contains(&port) {
                        return Err("remote_port must be 1..65535".into());
                    }
                    state.set_remote_port(Some(port as u16));
                }
                if let Some(enabled) = obj.get("remote_enabled") {
                    let enabled = enabled
                        .as_bool()
                        .ok_or("remote_enabled must be a boolean")?;
                    if state.remote_enabled() && !enabled {
                        drop_sessions = true;
                    }
                    state.set_remote_enabled(enabled);
                }
                if let Some(enabled) = obj.get("user_management_enabled") {
                    let enabled = enabled
                        .as_bool()
                        .ok_or("user_management_enabled must be a boolean")?;
                    if enabled && !state.user_management_enabled() {
                        drop_sessions = true;
                    }
                    state.set_user_management_enabled(enabled);
                }
                // The port binds at the next TCS start; a running listener
                // keeps its port.  Reported in the refreshed page.
                state.save().map_err(|e| e.to_string())?;
            }
            if drop_sessions {
                remote.lock().unwrap().drop_remote_sessions();
            }
            Ok(())
        }
        other => Err(format!("unknown settings page {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BlobBackend;
    use totalcontrol_link::client::{ClientEvent, Session};
    use totalcontrol_link::payload::channel_record;
    use totalcontrol_link::record::f32_value;

    #[test]
    fn served_our_ip_is_a_parseable_host_ip() {
        let served = served_our_ip();
        let ip = served.split_whitespace().next().unwrap_or("");
        assert!(ip.parse::<std::net::IpAddr>().is_ok(), "our_ip {served:?}");
    }

    #[test]
    fn meter_channels_take_18_per_bank_and_true_rms() {
        let mut words = [0u32; meter::SLOTS];
        // Bank slots 18 and 19 are padding the frame must skip.
        words[0] = meter::word(-12.0, -3.0, true);
        words[18] = meter::word(0.0, 0.0, false);
        words[20] = meter::word(-20.0, -20.0, false);
        words[40] = meter::word(-6.0, -6.0, false);
        let channels = meter_channels(&words);
        assert_eq!(channels.len(), 56);
        // RMS leaves the TotalMix sine normalisation behind.
        assert!((channels[0].rms_db - -12.0).abs() < 0.06, "rms {}", channels[0].rms_db);
        assert!((channels[0].peak_db - -3.0).abs() < 0.06);
        assert!(channels[0].over);
        assert!((channels[18].rms_db - -20.0).abs() < 0.06, "playback bank");
        assert!((channels[36].rms_db - -6.0).abs() < 0.06, "output bank");
        // FX slots ride at the meter floor, not 0.0 dB.
        assert_eq!(channels[54].rms_db, meter::FLOOR_DB);
        assert_eq!(channels[55].rms_db, meter::FLOOR_DB);
    }

    struct TestRig {
        backend: Arc<Mutex<Box<dyn Backend>>>,
        remote: Arc<Mutex<RemoteSessions>>,
        settings: Arc<Mutex<TcsSettings>>,
        mismatch: Arc<MismatchSlot>,
        path: PathBuf,
        dir: PathBuf,
    }

    fn rig(tag: &str, backend: Arc<Mutex<Box<dyn Backend>>>) -> TestRig {
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let mismatch = Arc::new(MismatchSlot::new());
        let dir = std::env::temp_dir()
            .join(format!("tc-link-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Settings saves land in the rig directory, never the real file.
        let settings = Arc::new(Mutex::new({
            let mut settings = TcsSettings::default();
            settings.save_path = Some(dir.join("tcs-settings.json"));
            settings
        }));
        let path = dir.join("link.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let shared = Arc::new(Shared {
            writers: Arc::new(Mutex::new(Vec::new())),
            dialog: Arc::new(Mutex::new(DialogState::default())),
            page_revisions: Arc::new(Mutex::new(HashMap::new())),
            engine: Arc::new(EngineShared::new()),
            dedupe: Arc::new(Mutex::new(DedupeStore::new())),
            units: Arc::new(UnitsSlot::new()),
            served_mock: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            switch: Arc::new(|_, _| Err("test rig has no unit switch".into())),
            engine_cache: Mutex::new(None),
        });
        let rig = TestRig {
            backend: Arc::clone(&backend),
            remote: Arc::clone(&remote),
            settings: Arc::clone(&settings),
            mismatch: Arc::clone(&mismatch),
            path: path.clone(),
            dir: dir.clone(),
        };
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let b = Arc::clone(&backend);
                let r = Arc::clone(&remote);
                let st = Arc::clone(&settings);
                let mm = Arc::clone(&mismatch);
                let sh = Arc::clone(&shared);
                std::thread::spawn(move || {
                    let reader = stream.try_clone().unwrap();
                    let _ = session(
                        Box::new(reader),
                        Box::new(stream),
                        PeerInfo { tcp: false, loopback: true },
                        b,
                        r,
                        Arc::new(AtomicU64::new(1)),
                        st,
                        mm,
                        "127.0.0.2:7010".into(),
                        sh,
                    );
                });
            }
        });
        rig
    }

    fn blob_rig(tag: &str) -> TestRig {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        {
            let mut guard = backend.lock().unwrap();
            guard.apply(&[channel_record(0, 0, 0x0002, 1.0)]);
        }
        rig(tag, backend)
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
    fn write_ack_dedupe_and_atomic_refusal() {
        let rig = blob_rig("write");
        let client = Session::connect_unix(&rig.path, Hello::new("t1".into())).unwrap();
        let snap = next_snapshot(&client);
        assert!(snap.iter().any(|(k, _)| *k == channel_record(0, 0, 0x0002, 0.0).0));
        client.send_set_batch(&[channel_record(0, 0, 0x0002, 0.0)], 41, 0, false).unwrap();
        let mut applied = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !applied {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                applied = ack.request_id == 41 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(applied, "write Acked applied");
        client.send_set_batch(&[channel_record(0, 0, 0x0002, 0.0)], 41, 0, false).unwrap();
        let mut replayed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !replayed {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                replayed = ack.request_id == 41 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(replayed, "duplicate Ack replayed");
        let bad_key = [0x02u8, 0x00, 0x10, 0x00];
        client.send_set_batch(&[(bad_key, f32_value(1.0))], 42, 0, false).unwrap();
        let mut refused = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !refused {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                refused = ack.request_id == 42 && matches!(ack.outcome, AckOutcome::Refused);
            }
        }
        assert!(refused, "bad batch refused");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn undo_action_reverts_link_write() {
        use totalcontrol_core::{MockDevice, RmeDevice};
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(
            Box::new(crate::core_backend::CoreBackend::new(
                MockDevice::open_ucx().expect("mock opens"),
            )) as Box<dyn Backend>,
        ));
        let rig = rig("undo", backend);
        let client = Session::connect_unix(&rig.path, Hello::new("undo-test".into())).unwrap();
        let snap = next_snapshot(&client);
        let mute_key = channel_record(0, 0, 0x0002, 0.0).0;
        let before = snap.iter().find(|(k, _)| *k == mute_key).map(|(_, v)| *v);
        let target = before.map(|v| v != f32_value(1.0)).unwrap_or(true);
        client
            .send_set_batch(&[channel_record(0, 0, 0x0002, if target { 1.0 } else { 0.0 })], 1, 0, false)
            .unwrap();
        let mut applied = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !applied {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                applied = ack.request_id == 1 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(applied, "write applied");
        // Reference the trait so the mock type is named in this scope.
        let _ = MockDevice::open_ucx().map(|d| d.model_name().to_string());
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
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn a_link_session_that_fell_behind_the_ring_resyncs_without_deadlock() {
        let rig = blob_rig("lost");
        let client = Session::connect_unix(&rig.path, Hello::new("lost-test".into())).unwrap();
        let _snap = next_snapshot(&client);
        // Push the shared change log past the client's cursor: the next
        // link_take reports Lost and the session must resync by snapshot.
        // The pre-fix scrutinee guard held the remote lock across the
        // Lost arm, whose own remote.lock() self-deadlocked the session
        // thread and wedged every backend/remote waiter behind it.
        {
            let mut remote = rig.remote.lock().unwrap();
            for _ in 0..(crate::remote_session::CHANGE_LOG_MAX + 16) {
                remote.record(&[([0x11, 0, 0, 0xb0], f32_value(1.0))], None);
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut resynced = false;
        while std::time::Instant::now() < deadline && !resynced {
            match client.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ClientEvent::Snapshot { .. }) => resynced = true,
                Ok(ClientEvent::Closed(e)) => panic!("link closed during resync: {e}"),
                _ => {}
            }
        }
        assert!(resynced, "fell-behind link session resynced by snapshot");
        // Both locks are free again: a further write applies and acks.
        client
            .send_set_batch(&[channel_record(0, 0, 0x0002, 1.0)], 77, 0, false)
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut applied = false;
        while std::time::Instant::now() < deadline && !applied {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                applied = ack.request_id == 77 && matches!(ack.outcome, AckOutcome::Applied);
            }
        }
        assert!(applied, "write after resync applied (locks free)");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }


    #[test]
    fn tcp_scoped_user_inside_and_outside_scope() {
        use crate::backend::BlobBackend;
        use totalcontrol_link::payload::cell_level_record;
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let settings = Arc::new(Mutex::new({
            let mut st = TcsSettings::default();
            st.save_path = Some(
                std::env::temp_dir().join(format!(
                    "tc-link-test-{}-tcp-users-settings.json",
                    std::process::id()
                )),
            );
            st.set_users(&[TcsSettings::make_user(
                "singer",
                "pw-singer",
                crate::tcs_settings::Rights::Scoped(vec![0]),
            )]);
            st
        }));
        let mismatch = Arc::new(MismatchSlot::new());
        let shared = Arc::new(Shared {
            writers: Arc::new(Mutex::new(Vec::new())),
            dialog: Arc::new(Mutex::new(DialogState::default())),
            page_revisions: Arc::new(Mutex::new(HashMap::new())),
            engine: Arc::new(EngineShared::new()),
            dedupe: Arc::new(Mutex::new(DedupeStore::new())),
            units: Arc::new(UnitsSlot::new()),
            served_mock: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            switch: Arc::new(|_, _| Err("test rig has no unit switch".into())),
            engine_cache: Mutex::new(None),
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        {
            let backend = Arc::clone(&backend);
            let remote = Arc::clone(&remote);
            let settings = Arc::clone(&settings);
            let mismatch = Arc::clone(&mismatch);
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let reader = stream.try_clone().unwrap();
                    let backend = Arc::clone(&backend);
                    let remote = Arc::clone(&remote);
                    let settings = Arc::clone(&settings);
                    let mismatch = Arc::clone(&mismatch);
                    let shared = Arc::clone(&shared);
                    std::thread::spawn(move || {
                        let _ = session(
                            Box::new(reader),
                            Box::new(stream),
                            PeerInfo { tcp: true, loopback: false },
                            backend,
                            remote,
                            Arc::new(AtomicU64::new(1)),
                            settings,
                            mismatch,
                            "127.0.0.1:7010".into(),
                            shared,
                        );
                    });
                }
            });
        }
        // Wrong token refused.
        let mut bad_hello = Hello::new("bad".into());
        bad_hello.user_name = Some("singer".into());
        assert!(Session::connect_tcp(&addr, bad_hello, Some("wrong")).is_err());
        // Right token: scoped session.
        let mut hello = Hello::new("gui".into());
        hello.user_name = Some("singer".into());
        let client = Session::connect_tcp(&addr, hello, Some("pw-singer")).unwrap();
        assert_eq!(client.hello_ack.rights, "scoped");
        assert_eq!(client.hello_ack.scope_pairs, vec![0]);
        let _ = next_snapshot(&client);
        // Inside scope: cell into pair 0.
        client
            .send_set_batch(&[cell_level_record(0, 0, false, -6.0)], 1, 0, false)
            .unwrap();
        // Outside scope: cell into pair 3.
        client
            .send_set_batch(&[cell_level_record(6, 0, false, -6.0)], 2, 0, false)
            .unwrap();
        let mut outcomes = std::collections::HashMap::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && outcomes.len() < 2 {
            if let Ok(ClientEvent::Ack(ack)) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                outcomes.insert(ack.request_id, ack.outcome);
            }
        }
        assert!(matches!(outcomes.get(&1), Some(AckOutcome::Applied)), "inside applied: {outcomes:?}");
        assert!(matches!(outcomes.get(&2), Some(AckOutcome::Refused)), "outside refused: {outcomes:?}");
        client.shutdown();
    }


    #[test]
    fn mismatch_sends_reference_snapshot_and_refuses_writes() {
        let rig = blob_rig("mismatch");
        rig.mismatch.publish(crate::mismatch::Pending::new(
            "Fireface UCX".into(),
            String::new(),
            "key".into(),
            vec![crate::mismatch::Item {
                group: crate::mismatch::Group::ChannelFx,
                text: "Input 1 gain differs".into(),
            }],
        ));
        let client = Session::connect_unix(&rig.path, Hello::new("mm-test".into())).unwrap();
        // The TCS-state reference snapshot arrives at connect even
        // while the question pends; it is what the GUI renders behind
        // the dialog. Deltas stay withheld (below).
        let reference = next_snapshot(&client);
        assert!(
            reference.iter().any(|(k, _)| *k == channel_record(0, 0, 0x0002, 1.0).0),
            "reference snapshot carries the loaded TCS-state"
        );
        // Writes refused.
        client
            .send_set_batch(&[channel_record(0, 0, 0x0002, 0.0)], 9, 0, false)
            .unwrap();
        let mut refused = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline && !refused {
            if let Ok(ClientEvent::Ack(ack)) = client.events.recv_timeout(Duration::from_millis(200)) {
                refused = ack.request_id == 9
                    && matches!(ack.outcome, AckOutcome::Refused)
                    && ack.reason.as_deref() == Some("startup question pending");
            }
        }
        assert!(refused, "write refused while mismatch pending");
        // Clearing delivers the snapshot.
        rig.mismatch.clear();
        let mut delivered = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline && !delivered {
            if let Ok(ClientEvent::Snapshot { .. }) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                delivered = true;
            }
        }
        assert!(delivered, "snapshot delivered after mismatch cleared");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn engine_status_arrives() {
        let rig = blob_rig("engine");
        let client = Session::connect_unix(&rig.path, Hello::new("engine-test".into())).unwrap();
        let _ = next_snapshot(&client);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut saw = false;
        while std::time::Instant::now() < deadline && !saw {
            if let Ok(ClientEvent::EngineStatus(status)) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                assert!(status.get("path").is_some());
                saw = true;
            }
        }
        assert!(saw, "engine status arrived");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn settings_startup_round_trip_and_atomic_refusal() {
        let rig = blob_rig("settings");
        let client = Session::connect_unix(&rig.path, Hello::new("settings-test".into())).unwrap();
        let _ = next_snapshot(&client);
        client.send_settings_get("startup", 1).unwrap();
        client
            .send_settings_set(
                "startup",
                serde_json::json!({ "policy": "device", "ovr_samples": 5 }),
                2,
            )
            .unwrap();
        let mut got_set = false;
        let mut got_get = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !(got_set && got_get) {
            match client.events.recv_timeout(Duration::from_millis(200)) {
                Ok(ClientEvent::SettingsResult(r)) if r.request_id == 2 => {
                    assert!(r.ok, "set ok: {:?}", r.errors);
                    // The retired `device` policy normalizes to `ask`:
                    // only the host answer persists.
                    assert_eq!(r.data.as_ref().and_then(|d| d.get("policy")).and_then(|v| v.as_str()), Some("ask"));
                    assert_eq!(r.data.as_ref().and_then(|d| d.get("ovr_samples")).and_then(|v| v.as_u64()), Some(5));
                    got_set = true;
                }
                Ok(ClientEvent::SettingsResult(r)) if r.request_id == 1 => got_get = r.ok,
                _ => {}
            }
        }
        assert!(got_set && got_get, "startup get/set round trip");
        // Unknown audio-device key refuses the whole request.
        client
            .send_settings_set("audio_device", serde_json::json!({ "bogus_key": 1 }), 3)
            .unwrap();
        let mut refused = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !refused {
            if let Ok(ClientEvent::SettingsResult(r)) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                refused = r.request_id == 3 && !r.ok;
            }
        }
        assert!(refused, "unknown key refused atomically");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn arc_page_emits_menu_and_validates_per_unit_assignments() {
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
            crate::core_backend::CoreBackend::new(
                totalcontrol_core::MockDevice::open_ucx().expect("mock opens"),
            ),
        )));
        let rig = rig("arc-menu", backend);
        let client = Session::connect_unix(&rig.path, Hello::new("arc-test".into())).unwrap();
        let _ = next_snapshot(&client);
        let ask = |client: &Session, op: &str, page: &str, id: u64, change: serde_json::Value| {
            if op == "get" {
                client.send_settings_get(page, id).unwrap();
            } else {
                client.send_settings_set(page, change, id).unwrap();
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if let Ok(ClientEvent::SettingsResult(r)) =
                    client.events.recv_timeout(Duration::from_millis(200))
                {
                    if r.request_id == id {
                        return r;
                    }
                }
            }
            panic!("no settings result for {id}");
        };
        let got = ask(&client, "get", "arc", 1, serde_json::json!({}));
        assert!(got.ok, "arc get ok: {:?}", got.errors);
        let data = got.data.clone().expect("arc data");
        assert_eq!(data["menu"]["tabs"].as_array().unwrap().len(), 2);
        assert_eq!(data["assignments_device"]["0"]["command"], "23");
        assert_eq!(data["encoder_function"], "main_default");
        assert_eq!(data["sys_ex_only"], false);

        let set = ask(
            &client,
            "set",
            "arc",
            2,
            serde_json::json!({ "assignments_device": { "0": { "command": "34", "mode": "toggle" } } }),
        );
        assert!(set.ok, "arc set ok: {:?}", set.errors);
        assert_eq!(set.data.as_ref().unwrap()["assignments_device"]["0"]["command"], "34");

        let sysex = ask(
            &client,
            "set",
            "arc",
            3,
            serde_json::json!({ "sys_ex_only": true }),
        );
        assert!(sysex.ok, "sys_ex_only write ok: {:?}", sysex.errors);
        assert_eq!(sysex.data.as_ref().unwrap()["sys_ex_only"], true);

        let menu_write = ask(
            &client,
            "set",
            "arc",
            4,
            serde_json::json!({ "menu": {} }),
        );
        assert!(!menu_write.ok, "menu write refused");

        let all_off = ask(
            &client,
            "set",
            "arc",
            5,
            serde_json::json!({ "arc_all_off_pc": true }),
        );
        assert!(all_off.ok, "all off ok: {:?}", all_off.errors);
        let data = all_off.data.as_ref().unwrap();
        assert_eq!(data["assignments_pc"]["0"]["command"], "-1");
        assert_eq!(data["assignments_device"]["0"]["command"], "34");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn arc_menu_is_served_without_a_device() {
        // No served unit: the dialog must still appear. The ungated
        // menu is emitted and writes store under the empty unit key.
        let rig = blob_rig("arc-offline");
        let client = Session::connect_unix(&rig.path, Hello::new("arc-offline".into())).unwrap();
        let _ = next_snapshot(&client);
        let ask = |client: &Session, op: &str, id: u64, change: serde_json::Value| {
            if op == "get" {
                client.send_settings_get("arc", id).unwrap();
            } else {
                client.send_settings_set("arc", change, id).unwrap();
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if let Ok(ClientEvent::SettingsResult(r)) =
                    client.events.recv_timeout(Duration::from_millis(200))
                {
                    if r.request_id == id {
                        return r;
                    }
                }
            }
            panic!("no settings result for {id}");
        };
        let got = ask(&client, "get", 1, serde_json::json!({}));
        assert!(got.ok, "offline arc get ok: {:?}", got.errors);
        let data = got.data.clone().expect("arc data");
        assert_eq!(data["menu"]["tabs"].as_array().unwrap().len(), 2);
        let set = ask(
            &client,
            "set",
            2,
            serde_json::json!({ "assignments_device": { "0": { "command": "34" } } }),
        );
        assert!(set.ok, "offline arc set ok: {:?}", set.errors);
        assert_eq!(set.data.as_ref().unwrap()["assignments_device"]["0"]["command"], "34");
        let again = ask(&client, "get", 3, serde_json::json!({}));
        assert_eq!(again.data.as_ref().unwrap()["assignments_device"]["0"]["command"], "34");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }

    #[test]
    fn mismatch_dialog_offer_accept_answer() {
        let rig = blob_rig("dialog");
        let client = Session::connect_unix(&rig.path, Hello::new("dialog-test".into())).unwrap();
        let _ = next_snapshot(&client);
        rig.mismatch.publish(crate::mismatch::Pending::new(
            "Fireface UCX".into(),
            String::new(),
            "key".into(),
            vec![crate::mismatch::Item {
                group: crate::mismatch::Group::ChannelFx,
                text: "Input 1 gain differs".into(),
            }],
        ));
        let mut show_id = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && show_id.is_none() {
            if let Ok(ClientEvent::DialogShow(show)) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                assert_eq!(show.page, "mismatch");
                show_id = Some(show.id);
            }
        }
        let id = show_id.expect("dialog offered");
        client.send_dialog_accept(id).unwrap();
        client.send_dialog_answer(id, "device").unwrap();
        let mut closed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !closed {
            if let Ok(ClientEvent::DialogClosed(closed_msg)) =
                client.events.recv_timeout(Duration::from_millis(200))
            {
                closed = closed_msg.id == id && closed_msg.reason == "answered";
            }
        }
        assert!(closed, "dialog closed after answer");
        let pending = rig.mismatch.current().expect("pending retained");
        assert!(pending.applying, "answer recorded");
        client.shutdown();
        let _ = std::fs::remove_dir_all(&rig.dir);
    }
}

/// The TCS audio-path service behind the link engine plane.
pub struct EngineShared {
    service: Arc<Mutex<Option<Arc<crate::audio_path_service::AudioPathService>>>>,
    /// The served unit's ALSA card id, resolved by the supervisor thread.
    pub card: Arc<Mutex<String>>,
}

impl EngineShared {
    pub fn new() -> EngineShared {
        EngineShared {
            service: Arc::new(Mutex::new(None)),
            card: Arc::new(Mutex::new(String::new())),
        }
    }

    fn ensure(&self) -> Option<Arc<crate::audio_path_service::AudioPathService>> {
        let mut guard = self.service.lock().unwrap();
        if guard.is_none() && !self.card.lock().unwrap().is_empty() {
            *guard = Some(Arc::new(crate::audio_path_service::AudioPathService::spawn(
                Arc::clone(&self.card),
            )));
        }
        guard.clone()
    }

    pub fn snapshot(&self) -> crate::audio_path_service::EngineSnapshot {
        match self.ensure() {
            Some(svc) => svc.snapshot(),
            None => crate::audio_path_service::EngineSnapshot::default(),
        }
    }

    pub fn send_intent(&self, intent: crate::audio_path_service::Intent) -> bool {
        match self.ensure() {
            Some(svc) => svc.send(intent),
            None => false,
        }
    }
}

fn frames_ms(frames: u32, rate: u32) -> f32 {
    frames as f32 * 1000.0 / rate.max(1) as f32
}

fn engine_latency(
    snap: &crate::audio_path_service::EngineSnapshot,
    audio_snapshot: &serde_json::Value,
) -> (Option<(String, String)>, Option<(String, String)>) {
    use totalcontrol_core::latency::{self, Personality};
    let model = audio_snapshot.get("model").and_then(|v| v.as_str()).unwrap_or("");
    let label = audio_snapshot.get("personality").and_then(|v| v.as_str());
    let iso = audio_snapshot.get("iso").and_then(|v| v.as_bool()).unwrap_or(false);
    let personality = Personality::from_model(model, label, iso);
    let clock_rate = snap.clock.map(|c| c.effective_rate()).unwrap_or(0);
    let rate = snap.stream.map(|s| s.rate).filter(|r| *r > 0).unwrap_or(clock_rate);
    let host_label = match totalcontrol_core::audio_path::classify(snap.owner, None) {
        totalcontrol_core::audio_path::AudioPath::External(
            totalcontrol_core::audio_path::ExternalOwner::Alsa,
        ) => "ring",
        _ => "graph",
    };
    let device_a = latency::device_out_or_horizon(personality, rate);
    let converter = match personality {
        Some(Personality::UcxIf0 | Personality::UcxIf5) => 7,
        Some(Personality::UcPc | Personality::UcAp) => 28,
        _ => {
            if rate > 128_000 {
                12
            } else {
                13
            }
        }
    };
    let out = device_a.and_then(|device_a| {
        let bus = device_a.saturating_sub(converter);
        match snap.stream {
        Some(card) => match snap.delay {
            Some(delay) => {
                let fill = snap.fill.unwrap_or(delay).min(delay);
                let usb = delay.saturating_sub(fill);
                let total = usb + bus + converter + fill;
                Some((
                    format!("{:.1} ms", frames_ms(total, card.rate)),
                    format!(
                        "{:.1} ms USB + {:.1} ms bus + {:.1} ms converter + {:.1} ms {host_label}",
                        frames_ms(usb, card.rate),
                        frames_ms(bus, card.rate),
                        frames_ms(converter, card.rate),
                        frames_ms(fill, card.rate)
                    ),
                ))
            }
            None => {
                let periods = if card.period > 0 { card.buffer / card.period } else { 0 };
                let summary = if periods >= 2 && periods * card.period == card.buffer {
                    format!(
                        "{:.1} ms ring ({} frames = {} × {})",
                        frames_ms(card.buffer, card.rate),
                        card.buffer,
                        periods,
                        card.period
                    )
                } else {
                    format!("{:.1} ms ring ({} frames)", frames_ms(card.buffer, card.rate), card.buffer)
                };
                Some((summary, " ".into()))
            }
        },
        None => {
            let quantum = snap.clock.map(|c| c.effective_quantum()).unwrap_or(0).max(1);
            let total = bus + converter + quantum;
            Some((
                format!("{:.1} ms", frames_ms(total, rate)),
                format!(
                    "{:.1} ms USB + {:.1} ms bus + {:.1} ms converter + {:.1} ms {host_label}",
                    frames_ms(0, rate),
                    frames_ms(bus, rate),
                    frames_ms(converter, rate),
                    frames_ms(quantum, rate)
                ),
            ))
        }
        }
    });
    // PwClock::effective_quantum is inherent; the call above needs the type in scope via snap.clock.
    let input = match (personality.and_then(|p| latency::device_in(p, rate)), snap.capture_delay) {
        (Some(device_in), Some(capture)) => {
            let total = capture + device_in;
            Some((
                format!("{:.1} ms", frames_ms(total, rate)),
                format!(
                    "{:.1} ms capture (live) + {:.1} ms device in",
                    frames_ms(capture, rate),
                    frames_ms(device_in, rate)
                ),
            ))
        }
        _ => None,
    };
    (out, input)
}

fn engine_status_json(
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    engine: &EngineShared,
    settings: &Arc<Mutex<TcsSettings>>,
) -> serde_json::Value {
    let snap = engine.snapshot();
    let (
        audio_snapshot,
        undo_depth,
        redo_depth,
        layout_occupied,
        channel_trims,
        snapshot_dirty,
        layout_current,
        preset_selected,
        channel_visibility,
        surface_windows,
    ) = {
        let guard = backend.lock().unwrap();
        let (undo_depth, redo_depth) = guard.journal_depths();
        (
            guard.audio_snapshot(),
            undo_depth,
            redo_depth,
            guard.layout_occupied(),
            guard.channel_trims(),
            guard.snapshot_dirty(),
            guard.active_layout(),
            guard.preset_selected(),
            guard.channel_visibility(),
            guard.surface_windows(),
        )
    };
    let audio_snapshot = audio_snapshot.unwrap_or(serde_json::json!({}));
    let (latency_out, latency_in) = engine_latency(&snap, &audio_snapshot);
    let path = totalcontrol_core::audio_path::classify(snap.owner, None);
    let path_name = match path {
        totalcontrol_core::audio_path::AudioPath::PipeWire => "pipewire",
        totalcontrol_core::audio_path::AudioPath::External(
            totalcontrol_core::audio_path::ExternalOwner::Jack,
        ) => "jack",
        totalcontrol_core::audio_path::AudioPath::External(
            totalcontrol_core::audio_path::ExternalOwner::Alsa,
        ) => "alsa",
        totalcontrol_core::audio_path::AudioPath::External(_) => "external",
        totalcontrol_core::audio_path::AudioPath::Idle => "idle",
    };
    let conductor = pw_clock_conductor(&snap);
    let s = settings.lock().unwrap();
    let mut status = serde_json::json!({
        "path": path_name,
        "owner": format!("{:?}", snap.owner).to_lowercase(),
        "owner_comm": snap.owner_comm,
        "conductor": conductor,
        "stream": snap.stream.map(|st| serde_json::json!({
            "rate": st.rate, "period": st.period, "buffer": st.buffer, "channels": st.channels,
        })),
        "pcm_delay": snap.delay,
        "pcm_fill": snap.fill,
        "pcm_capture_delay": snap.capture_delay,
        "pcm_capture_fill": snap.capture_fill,
        "pcm_state": snap.pcm_state,
        "clock": snap.clock.map(|c| serde_json::json!({
            "rate": c.rate, "quantum": c.quantum,
            "force_rate": c.force_rate, "force_quantum": c.force_quantum,
            "min_quantum": c.min_quantum, "max_quantum": c.max_quantum,
        })),
        "graph_quantum": snap.graph_quantum,
        "device_rate": audio_snapshot.get("current_rate").cloned().unwrap_or(serde_json::Value::Null),
        "sink_running": snap.sink_running,
        "host_volume": snap.host_volume.map(|(pct, db)| serde_json::json!([pct, db])),
        "reprepare_gen": snap.reprepare_gen,
        "reprepare_ok": snap.reprepare_ok,
        "desired_rate": s.desired_rate(),
        "desired_quantum": s.desired_quantum(),
        "diagnostics": audio_snapshot.get("diagnostics").cloned().unwrap_or(serde_json::Value::Null),
        "latency_out": latency_out.map(|(summary, breakdown)| serde_json::json!({ "summary": summary, "breakdown": breakdown })),
        "latency_in": latency_in.map(|(summary, breakdown)| serde_json::json!({ "summary": summary, "breakdown": breakdown })),
        // Journal depths for the client's Undo/Redo dimming. They ride the
        // session-status plane so every client follows the server journal.
        "undo_depth": undo_depth,
        "redo_depth": redo_depth,
        // Stored layout slots by server slot presence: a stored layout
        // that hides no channel sets no served mask bit, so slot
        // presence cannot be derived from the records alone.
        "layout_occupied": layout_occupied,
        // Host-only channel trim with no Remote wire property: the
        // non-zero trims, each [block, internal index, dB]. Absence
        // means trim 0. Trim writes the device, so it is TCS state.
        // The snapshot load preferences are GUI-local and never
        // ride this plane.
        "channel_trims": channel_trims,
        // Server-computed snapshot dirty flag (default recall
        // scope): every GUI adopts it, so an edit from any origin
        // marks every GUI dirty.
        "snapshot_dirty": snapshot_dirty,
        // The layout slot last recalled (1-based, 0 = none): a GUI
        // adopts a recall's hide set only when this echo matches the
        // slot it requested, so a rapid second recall cannot be
        // satisfied by the first recall's set.
        "layout_current": layout_current,
        // The remembered preset-menu selections (TCS-state): each
        // [family, sub, block, channel, zero-based slot]. Sub 0 is
        // Recall, sub 1 is Factory. Every GUI highlights its list
        // from this one server list.
        "preset_selected": preset_selected,
    });
    // The per-channel controller-visibility masks (TCS-state):
    // each [block, channel, mask]. The key stays absent until a
    // GUI first publishes a document, so a linked GUI seeds TCS
    // from its local masks exactly once; once published (even as
    // an empty list) the server document is authoritative.
    if let Some(entries) = channel_visibility {
        status["channel_visibility"] = serde_json::json!(entries);
    }
    // The current window of every TCS-run surface instance:
    // [key, [[block, channel], ...]]. Runtime membership, always
    // present (empty while no surface runs), so a GUI paints the
    // remote tint for windows TCS runs (§9.1).
    status["surface_windows"] = serde_json::json!(
        surface_windows
            .iter()
            .map(|(key, window)| {
                serde_json::json!([
                    key,
                    window
                        .iter()
                        .map(|cid| {
                            let (block, channel) =
                                totalcontrol_core::controllers::strip_filter::block_of(*cid);
                            serde_json::json!([block, channel])
                        })
                        .collect::<Vec<_>>(),
                ])
            })
            .collect::<Vec<_>>()
    );
    status
}

fn pw_clock_conductor(
    snap: &crate::audio_path_service::EngineSnapshot,
) -> Option<serde_json::Value> {
    let clock = snap.clock?;
    let list = totalcontrol_core::pw_clock::conductors()?;
    let chosen = totalcontrol_core::pw_clock::select_conductor(
        &list,
        clock.effective_rate(),
        clock.effective_quantum(),
    )?;
    Some(serde_json::json!({
        "name": chosen.name,
        "node_id": chosen.node_id,
        "force_rate": chosen.force_rate,
        "force_quantum": chosen.force_quantum,
        "lock_rate": chosen.lock_rate,
        "lock_quantum": chosen.lock_quantum,
    }))
}
