//! GUI link client (CLIENT-SPEC): a TCS connection in place of the
//! in-process device service.
//!
//! Slice 1 is read-only.  The session thread maintains the served
//! record set, projects it to the typed model, and publishes scene
//! generations the Tick handler pulls into the Mirror.  Meter frames
//! write the shared meter bus directly.  Writes are discarded:
//! the Mirror command inbox has no consumer in this mode.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use totalcontrol_core::{MockDevice, Scene};
use totalcontrol_link::client::{ClientEvent, Session};
use totalcontrol_link::payload::Hello;
use totalcontrol_link::record::Record;

use crate::app::DeviceHandle;
use crate::device_service::{Mirror, Snapshot};

pub const READ_ONLY_NOTICE: &str =
    "Connected to TCS — mixer controls are live. Settings and dialogs arrive in slice 4.";

struct Shared {
    scene: Scene,
    generation: u64,
    seen: u64,
    connected: bool,
    notice: Option<String>,
    pending_export: Option<String>,
    settings: std::collections::HashMap<String, (u64, serde_json::Value)>,
    engine: Option<serde_json::Value>,
    dialog: Option<(u64, String, serde_json::Value)>,
    snapshot_names: [String; 8],
}

pub enum Outbound {
    Action { name: String, params: serde_json::Value },
    SettingsGet { page: String },
    SettingsSet { page: String, change: serde_json::Value },
    DialogAccept(u64),
    DialogAnswer { id: u64, choice: String },
    RenameSnapshot { slot: usize, name: String },
}

pub struct LinkUpdate {
    pub scene: Scene,
    pub connected: bool,
    pub notice: Option<String>,
    pub settings: std::collections::HashMap<String, (u64, serde_json::Value)>,
    pub engine: Option<serde_json::Value>,
    pub dialog: Option<(u64, String, serde_json::Value)>,
    pub snapshot_names: [String; 8],
}

pub struct LinkHandle {
    shared: Arc<Mutex<Shared>>,
    action_tx: std::sync::mpsc::Sender<Outbound>,
}

pub struct LinkInit {
    pub device: DeviceHandle,
    pub handle: LinkHandle,
}

impl LinkHandle {
    /// Queue one named action for the session thread.
    pub fn action(&self, name: &str, params: serde_json::Value) {
        let _ = self.action_tx.send(Outbound::Action { name: name.to_string(), params });
    }

    pub fn settings_get(&self, page: &str) {
        let _ = self.action_tx.send(Outbound::SettingsGet { page: page.to_string() });
    }

    pub fn settings_set(&self, page: &str, change: serde_json::Value) {
        let _ = self.action_tx.send(Outbound::SettingsSet { page: page.to_string(), change });
    }

    pub fn dialog_accept(&self, id: u64) {
        let _ = self.action_tx.send(Outbound::DialogAccept(id));
    }

    pub fn dialog_answer(&self, id: u64, choice: &str) {
        let _ = self
            .action_tx
            .send(Outbound::DialogAnswer { id, choice: choice.to_string() });
    }

    pub fn rename_snapshot(&self, slot: usize, name: &str) {
        let _ = self
            .action_tx
            .send(Outbound::RenameSnapshot { slot, name: name.to_string() });
    }

    /// Take a completed scene export document, if one arrived.
    pub fn take_export(&self) -> Option<String> {
        self.shared.lock().unwrap().pending_export.take()
    }

    /// The next published state, if the session thread moved since the
    /// last pull.
    pub fn take_update(&self) -> Option<LinkUpdate> {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation == shared.seen && shared.notice.is_none() {
            return None;
        }
        shared.seen = shared.generation;
        Some(LinkUpdate {
            scene: shared.scene.clone(),
            connected: shared.connected,
            notice: shared.notice.take(),
            settings: shared.settings.clone(),
            engine: shared.engine.clone(),
            dialog: shared.dialog.clone(),
            snapshot_names: shared.snapshot_names.clone(),
        })
    }
}

fn instance_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("gui-{}-{}", std::process::id(), now.as_micros())
}

fn mock_handle(model: &str) -> DeviceHandle {
    let upper = model.to_ascii_uppercase();
    let mock = if upper.contains("UCX") {
        MockDevice::open_ucx()
    } else if upper.contains("BABYFACE") || upper.contains("CLASSIC") {
        MockDevice::open_babyface_classic()
    } else {
        MockDevice::open_uc()
    };
    match mock {
        Ok(m) => DeviceHandle::Mock(m),
        Err(_) => DeviceHandle::open_mock(),
    }
}

/// Connect to the TCS link at `path`: synchronous handshake and first
/// snapshot, then a session thread owns the connection.
pub fn connect(path: &Path) -> Result<LinkInit, String> {
    let mut last_err = String::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut session, hello_ack) = loop {
        let hello = Hello::new(instance_id());
        match Session::connect_unix(path, hello) {
            Ok(s) => {
                let ack = s.hello_ack.clone();
                break (s, ack);
            }
            Err(e) => {
                last_err = e;
                if Instant::now() >= deadline {
                    return Err(format!("cannot connect to TCS link {}: {last_err}", path.display()));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let model = if hello_ack.device.model.is_empty() {
        "Fireface UCX".to_string()
    } else {
        hello_ack.device.model.clone()
    };
    // First snapshot, synchronously.
    let mut records: BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value> =
        BTreeMap::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match session.events.recv_timeout(Duration::from_millis(250)) {
            Ok(ClientEvent::Snapshot { records: snap, .. }) => {
                for (k, v) in snap {
                    records.insert(k, v);
                }
                break;
            }
            Ok(ClientEvent::Closed(e)) => return Err(format!("link closed during snapshot: {e}")),
            Ok(_) => {}
            Err(_) => {
                if Instant::now() >= deadline {
                    return Err("timed out waiting for the TCS snapshot".into());
                }
            }
        }
    }
    let initial_records: Vec<Record> = records.iter().map(|(k, v)| (*k, *v)).collect();
    let scene = totalcontrol_link::project::records_to_scene(&model, &initial_records);
    let meters = Arc::new(Mutex::new(crate::device_service::MeterSnapshot::default()));
    let shared = Arc::new(Mutex::new(Shared {
        scene: scene.clone(),
        generation: 0,
        seen: 0,
        connected: true,
        notice: None,
        pending_export: None,
        settings: std::collections::HashMap::new(),
        engine: None,
        dialog: None,
        snapshot_names: Default::default(),
    }));
    let (commands, inbox) = crate::device_service::CommandSender::pair();
    let info = {
        let mock = mock_handle(&model);
        crate::device_service::capture_info(&mock)
    };
    let device = DeviceHandle::Mirror(Mirror::new(
        Snapshot {
            scene,
            info,
            connected: true,
            hardware_volume: None,
            panel_selection: None,
            at: Instant::now(),
            errors: vec![READ_ONLY_NOTICE.to_string()],
        },
        commands,
        Arc::clone(&meters),
    ));
    let (action_tx, action_rx) = std::sync::mpsc::channel::<Outbound>();
    let handle = LinkHandle { shared: Arc::clone(&shared), action_tx };
    let owned_path = path.to_path_buf();
    std::thread::spawn(move || {
        session_loop(owned_path, session, records, model, shared, meters, inbox, action_rx);
    });
    Ok(LinkInit { device, handle })
}

fn publish(shared: &Arc<Mutex<Shared>>, model: &str, records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>) {
    let list: Vec<Record> = records.iter().map(|(k, v)| (*k, *v)).collect();
    let scene = totalcontrol_link::project::records_to_scene(model, &list);
    let names = snapshot_names(records);
    let mut shared = shared.lock().unwrap();
    shared.scene = scene;
    shared.snapshot_names = names;
    shared.generation += 1;
    shared.connected = true;
}

/// The eight snapshot slot names from the served block-5 name buffers.
fn snapshot_names(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) -> [String; 8] {
    std::array::from_fn(|slot| {
        let mut buf = [0u8; 32];
        for chunk in 0..8 {
            let property = 0x0014u16 + slot as u16 + (chunk as u16) * 0x100;
            if let Some(value) = records.get(&totalcontrol_link::payload::block5_record(property, [0u8; 4]).0) {
                buf[chunk * 4..chunk * 4 + 4].copy_from_slice(value);
            }
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(32);
        String::from_utf8_lossy(&buf[..end]).trim_end().to_string()
    })
}

fn rename_snapshot_records(
    session: &Session,
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    slot: usize,
    name: &str,
    writes: &mut WriteState,
) {
    if slot >= 8 {
        return;
    }
    // Current 32-byte buffer from served records; replace prefix+terminator.
    let mut buf = [0u8; 32];
    for chunk in 0..8 {
        let property = 0x0014u16 + slot as u16 + (chunk as u16) * 0x100;
        if let Some(value) = records.get(&totalcontrol_link::payload::block5_record(property, [0u8; 4]).0) {
            buf[chunk * 4..chunk * 4 + 4].copy_from_slice(value);
        }
    }
    for (i, b) in name.bytes().take(31).enumerate() {
        buf[i] = b;
    }
    if name.len() < 32 {
        buf[name.len()] = 0;
    }
    let mut chunk_records = Vec::with_capacity(8);
    for chunk in 0..8 {
        let property = 0x0014u16 + slot as u16 + (chunk as u16) * 0x100;
        let mut value = [0u8; 4];
        value.copy_from_slice(&buf[chunk * 4..chunk * 4 + 4]);
        chunk_records.push(totalcontrol_link::payload::block5_record(property, value));
    }
    writes.next_request += 1;
    let _ = session.send_set_batch(&chunk_records, writes.next_request, 0, false);
}

fn write_meters(bus: &Arc<Mutex<crate::device_service::MeterSnapshot>>, frame: &totalcontrol_link::payload::MeterFrame) {
    let mut snap = bus.lock().unwrap();
    let peak = |i: usize| frame.channels.get(i).map(|c| c.peak_db).unwrap_or(f32::NEG_INFINITY);
    let rms = |i: usize| frame.channels.get(i).map(|c| c.rms_db).unwrap_or(f32::NEG_INFINITY);
    let over = |i: usize| frame.channels.get(i).map(|c| c.over).unwrap_or(false);
    for i in 0..18 {
        snap.inputs[i] = rms(i);
        snap.input_peaks[i] = peak(i);
        snap.playbacks[i] = rms(18 + i);
        snap.playback_peaks[i] = peak(18 + i);
        snap.outputs[i] = rms(36 + i);
        snap.output_peaks[i] = peak(36 + i);
    }
    if let Some(fx) = frame.channels.get(54) {
        snap.fx[0] = fx.rms_db;
    }
    if let Some(fx) = frame.channels.get(55) {
        snap.fx[1] = fx.rms_db;
    }
    snap.input_ovr = Some(std::array::from_fn(|i| over(i)));
    snap.playback_ovr = Some(std::array::from_fn(|i| over(18 + i)));
    snap.output_ovr = Some(std::array::from_fn(|i| over(36 + i)));
    snap.connected = true;
    snap.active = frame.channels.iter().any(|c| c.rms_db > -60.0);
    snap.at = Some(Instant::now());
}

fn session_loop(
    path: PathBuf,
    mut session: Session,
    mut records: BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    model: String,
    shared: Arc<Mutex<Shared>>,
    meters: Arc<Mutex<crate::device_service::MeterSnapshot>>,
    inbox: Arc<crate::device_service::CommandInbox>,
    action_rx: std::sync::mpsc::Receiver<Outbound>,
) {
    let mut writes = WriteState::default();
    loop {
        while let Ok(outbound) = action_rx.try_recv() {
            writes.next_request += 1;
            let request_id = writes.next_request;
            match outbound {
                Outbound::Action { name, params } => {
                    let _ = session.send_action(&name, params, request_id);
                }
                Outbound::SettingsGet { page } => {
                    let _ = session.send_settings_get(&page, request_id);
                }
                Outbound::SettingsSet { page, change } => {
                    let _ = session.send_settings_set(&page, change, request_id);
                }
                Outbound::DialogAccept(id) => {
                    let _ = session.send_dialog_accept(id);
                }
                Outbound::DialogAnswer { id, choice } => {
                    let _ = session.send_dialog_answer(id, &choice);
                }
                Outbound::RenameSnapshot { slot, name } => {
                    rename_snapshot_records(&session, &records, slot, &name, &mut writes);
                }
            }
        }
        drain_writes(&inbox, &session, &shared, &mut writes, &model);
        match session.events.recv_timeout(Duration::from_millis(5)) {
            Ok(ClientEvent::Snapshot { records: snap, .. }) => {
                records = snap.into_iter().collect();
                publish(&shared, &model, &records);
            }
            Ok(ClientEvent::Delta { records: delta, .. }) => {
                for (k, v) in delta {
                    records.insert(k, v);
                }
                publish(&shared, &model, &records);
            }
            Ok(ClientEvent::Meters(frame)) => write_meters(&meters, &frame),
            Ok(ClientEvent::SettingsResult(result)) => {
                if result.ok {
                    if let Some(data) = result.data {
                        let mut shared = shared.lock().unwrap();
                        shared
                            .settings
                            .insert(result.page.clone(), (result.revision, data));
                        shared.generation += 1;
                    }
                }
            }
            Ok(ClientEvent::Event(event)) if event.kind == "settings_changed" => {
                if let Some(page) = event.detail.get("page").and_then(|v| v.as_str()) {
                    writes.next_request += 1;
                    let _ = session.send_settings_get(page, writes.next_request);
                }
            }
            Ok(ClientEvent::DialogShow(show)) => {
                let mut shared = shared.lock().unwrap();
                shared.dialog = Some((show.id, show.page, show.payload));
                shared.generation += 1;
            }
            Ok(ClientEvent::DialogClosed(closed)) => {
                let mut shared = shared.lock().unwrap();
                if shared.dialog.as_ref().is_some_and(|(id, _, _)| *id == closed.id) {
                    shared.dialog = None;
                }
                shared.generation += 1;
            }
            Ok(ClientEvent::EngineStatus(status)) => {
                if let Some(diag) = status.get("diagnostics") {
                    if let Ok(counters) =
                        serde_json::from_value::<totalcontrol_core::fireface::abi::HwdepDiagnostics>(
                            diag.clone(),
                        )
                    {
                        meters.lock().unwrap().counters = Some(counters);
                    }
                }
                let mut shared = shared.lock().unwrap();
                shared.engine = Some(status);
                shared.generation += 1;
            }
            Ok(ClientEvent::ActionResult(result)) => {
                if let Some(data) = result.data {
                    shared.lock().unwrap().pending_export = Some(data);
                }
            }
            Ok(ClientEvent::Gap { .. }) => {
                let _ = session.request_resync();
            }
            Ok(ClientEvent::Event(event)) if event.kind == "epoch_close" => {
                session.shutdown();
                match reconnect(&path) {
                    Some(s) => session = s,
                    None => {
                        mark_disconnected(&shared);
                        return;
                    }
                }
            }
            Ok(ClientEvent::Closed(_)) => {
                session.shutdown();
                match reconnect(&path) {
                    Some(s) => session = s,
                    None => {
                        mark_disconnected(&shared);
                        return;
                    }
                }
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                mark_disconnected(&shared);
                return;
            }
        }
    }
}

fn mark_disconnected(shared: &Arc<Mutex<Shared>>) {
    let mut s = shared.lock().unwrap();
    s.connected = false;
    s.generation += 1;
}

fn reconnect(path: &Path) -> Option<Session> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let hello = Hello::new(instance_id());
        if let Ok(s) = Session::connect_unix(path, hello) {
            return Some(s);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Fader/mute write translation and gesture bookkeeping (slice 2).
/// Other Mirror commands (Run closures, scene apply) have no typed
/// link form yet; they are dropped here and arrive in slice 3.
#[derive(Default)]
struct WriteState {
    next_request: u64,
    gesture_id: u64,
    last_write: Option<Instant>,
    last_key: Option<(u8, usize, usize)>,
    noticed_drop: bool,
}

fn volume_record(
    channel: totalcontrol_core::ChannelId,
    output: usize,
    value: f32,
) -> totalcontrol_link::record::Record {
    use totalcontrol_core::ChannelId;
    let db = if value <= 0.0 {
        -300.0
    } else {
        (20.0 * value.log10()).clamp(-65.0, 6.0)
    };
    match channel {
        ChannelId::Input(i) => {
            totalcontrol_link::payload::cell_level_record((output * 2) as u8, i as u8, false, db)
        }
        ChannelId::Playback(i) => {
            totalcontrol_link::payload::cell_level_record((output * 2) as u8, i as u8, true, db)
        }
        ChannelId::Output(i) => totalcontrol_link::payload::fader_record(i as u8, 0, db),
    }
}

fn mute_record(
    channel: totalcontrol_core::ChannelId,
    mute: bool,
) -> totalcontrol_link::record::Record {
    use totalcontrol_core::ChannelId;
    let (block, index) = match channel {
        ChannelId::Input(i) => (0u8, i),
        ChannelId::Playback(i) => (1u8, i),
        ChannelId::Output(i) => (2u8, i),
    };
    totalcontrol_link::payload::channel_record(block, index as u8, 0x0002, if mute { 1.0 } else { 0.0 })
}

fn drain_writes(
    inbox: &Arc<crate::device_service::CommandInbox>,
    session: &Session,
    shared: &Arc<Mutex<Shared>>,
    state: &mut WriteState,
    model: &str,
) {
    use crate::device_service::Command;
    let commands = inbox.drain();
    if commands.is_empty() {
        return;
    }
    let mut records: Vec<totalcontrol_link::record::Record> = Vec::new();
    let mut pending_actions: Vec<RecorderAction> = Vec::new();
    let mut gesture_key: Option<(u8, usize, usize)> = None;
    for command in commands {
        match command {
            Command::SetVolume(channel, output, value) => {
                use totalcontrol_core::ChannelId;
                gesture_key = Some(match channel {
                    ChannelId::Input(i) => (0, i, output),
                    ChannelId::Playback(i) => (1, i, output),
                    ChannelId::Output(i) => (2, i, output),
                });
                records.push(volume_record(channel, output, value));
            }
            Command::SetMute(channel, mute) => {
                records.push(mute_record(channel, mute));
            }
            Command::ApplyScene(_) => {
                note_once(shared, state, "Scene apply arrives in slice 3.");
            }
            Command::Run(f) => {
                let mut handle = DeviceHandle::LinkRecorder(Recorder::new(model));
                f(&mut handle);
                if let DeviceHandle::LinkRecorder(rec) = handle {
                    records.extend(rec.records);
                    for action in rec.actions {
                        pending_actions.push(action);
                    }
                }
            }
            Command::Stop => {}
        }
    }
    if records.is_empty() && pending_actions.is_empty() {
        return;
    }
    let now = Instant::now();
    let new_gesture = match (state.last_write, gesture_key, state.last_key) {
        (Some(last), Some(key), Some(prev)) => {
            now.duration_since(last) > Duration::from_millis(700) || key != prev
        }
        _ => true,
    };
    if new_gesture {
        state.gesture_id += 1;
    }
    if gesture_key.is_some() {
        state.last_key = gesture_key;
    }
    state.last_write = Some(now);
    state.next_request += 1;
    if !records.is_empty() {
        state.next_request += 1;
        let _ = session.send_set_batch(&records, state.next_request, state.gesture_id, false);
    }
    for action in pending_actions {
        state.next_request += 1;
        let request_id = state.next_request;
        match action {
            RecorderAction::AudioSetting(change) => {
                let _ = session.send_action(
                    "audio_setting",
                    serde_json::json!({ "change": change }),
                    request_id,
                );
            }
            RecorderAction::Trim { block, index, db } => {
                let _ = session.send_action(
                    "set_trim",
                    serde_json::json!({ "block": block, "index": index, "db": db }),
                    request_id,
                );
            }
            RecorderAction::ResetCode(code) => {
                let _ = session.send_action(
                    "reset_mix",
                    serde_json::json!({ "code": code }),
                    request_id,
                );
            }
            RecorderAction::Scene(scene) => {
                let records = totalcontrol_link::unproject::scene_to_records(&scene);
                let blob = totalcontrol_link::record::encode_records(&records);
                let _ = session.send_action(
                    "apply_scene_records",
                    serde_json::json!({ "blob_hex": hex_encode(&blob) }),
                    request_id,
                );
            }
        }
    }
}

fn note_once(shared: &Arc<Mutex<Shared>>, state: &mut WriteState, message: &str) {
    if !state.noticed_drop {
        state.noticed_drop = true;
        shared.lock().unwrap().notice = Some(message.to_string());
    }
}

/// One non-record intent captured from a Mirror setter closure.
pub enum RecorderAction {
    AudioSetting(serde_json::Value),
    Trim { block: u8, index: usize, db: f32 },
    Scene(Box<Scene>),
    ResetCode(i64),
}

/// A recording `RmeDevice`: setters delegate to an inner mock and
/// translate into link records or actions.  Getters read the mock.
pub struct Recorder {
    inner: MockDevice,
    pub records: Vec<totalcontrol_link::record::Record>,
    pub actions: Vec<RecorderAction>,
}

fn kind_block(channel: totalcontrol_core::ChannelId) -> (u8, usize) {
    use totalcontrol_core::ChannelId;
    match channel {
        ChannelId::Input(i) => (0, i),
        ChannelId::Playback(i) => (1, i),
        ChannelId::Output(i) => (2, i),
    }
}

fn db_of(value: f32) -> f32 {
    if value <= 0.0 { -300.0 } else { (20.0 * value.log10()).clamp(-65.0, 6.0) }
}

fn cell_level(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    gain: f32,
) -> Option<totalcontrol_link::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(totalcontrol_link::payload::cell_level_record(block as u8, src as u8, pb, db_of(gain)))
}

fn cell_pan(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    pan: f32,
) -> Option<totalcontrol_link::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(totalcontrol_link::payload::cell_record(block as u8, src as u8, pb, 1, pan))
}

fn cell_flags(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    flags: f32,
) -> Option<totalcontrol_link::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(totalcontrol_link::payload::cell_record(block as u8, src as u8, pb, 2, flags))
}

impl Recorder {
    pub fn new(model: &str) -> Recorder {
        let upper = model.to_ascii_uppercase();
        let inner = if upper.contains("UCX") {
            MockDevice::open_ucx()
        } else if upper.contains("BABYFACE") || upper.contains("CLASSIC") {
            MockDevice::open_babyface_classic()
        } else {
            MockDevice::open_uc()
        }
        .unwrap_or_else(|_| MockDevice::open_ucx().expect("mock UCX opens"));
        Recorder { inner, records: Vec::new(), actions: Vec::new() }
    }

    pub fn kind(&self) -> crate::app::DeviceKind {
        if self.inner.is_uc() {
            crate::app::DeviceKind::MockUc
        } else if self.inner.is_babyface_classic() {
            crate::app::DeviceKind::MockBabyfaceClassic
        } else {
            crate::app::DeviceKind::MockUcx
        }
    }

    fn chan(&mut self, block: u8, idx: usize, prop: u16, v: f32) {
        self.records.push(totalcontrol_link::payload::channel_record(block, idx as u8, prop, v));
    }
    fn chan_on(&mut self, block: u8, idx: usize, prop: u16, on: bool) {
        self.chan(block, idx, prop, if on { 1.0 } else { 0.0 });
    }
    fn chan3(&mut self, prop: u16, v: f32) {
        self.records.push(totalcontrol_link::payload::block3_record(prop, v));
    }
    fn audio(&mut self, key: &str, v: impl Into<serde_json::Value>) {
        self.actions
            .push(RecorderAction::AudioSetting(serde_json::json!({ key: v.into() })));
    }

    fn emit_eq(&mut self, block: u8, idx: usize, eq: &totalcontrol_core::channel::InputEq) {
        self.chan_on(block, idx, 0x0016, eq.enabled);
        self.chan_on(block, idx, 0x0015, eq.low_cut_enabled);
        self.chan(block, idx, 0x0018, eq.low_cut_freq_hz as f32);
        self.chan(block, idx, 0x0017, (eq.low_cut_slope_db_oct / 6).saturating_sub(1) as f32);
        let freqs = [0x0019u16, 0x001c, 0x001f];
        let qs = [0x001au16, 0x001d, 0x0020];
        let gains = [0x001bu16, 0x001e, 0x0021];
        for (i, band) in eq.bands.iter().enumerate() {
            self.chan(block, idx, freqs[i], band.freq_hz as f32);
            self.chan(block, idx, qs[i], band.q);
            self.chan(block, idx, gains[i], band.gain_db);
        }
        use totalcontrol_core::channel::EqBandType;
        self.chan(block, idx, 0x0022, if matches!(eq.bands[0].band_type, EqBandType::LowShelf) { 1.0 } else { 0.0 });
        self.chan(block, idx, 0x0023, match eq.bands[2].band_type {
            EqBandType::HighShelf => 1.0,
            EqBandType::LowPass => 2.0,
            _ => 0.0,
        });
    }

    fn emit_dynamics(&mut self, block: u8, idx: usize, d: &totalcontrol_core::Dynamics) {
        self.chan_on(block, idx, 0x0025, d.on);
        self.chan_on(block, idx, 0x0024, d.auto_level);
        self.chan(block, idx, 0x0029, d.gain_db);
        self.chan(block, idx, 0x002a, d.attack_ms as f32 + 1.0);
        self.chan(block, idx, 0x002b, d.release_ms as f32 + 1.0);
        self.chan(block, idx, 0x002c, d.comp_threshold_db);
        self.chan(block, idx, 0x002d, d.comp_ratio);
        self.chan(block, idx, 0x002e, d.exp_threshold_db);
        self.chan(block, idx, 0x002f, d.exp_ratio);
        self.chan(block, idx, 0x0026, d.auto_max_gain_db);
        self.chan(block, idx, 0x0027, d.auto_headroom_db);
        self.chan(block, idx, 0x0028, d.auto_rise_s);
    }

    fn emit_reverb(&mut self, rev: &totalcontrol_core::Reverb) {
        self.chan3(0x002c, if rev.on { 1.0 } else { 0.0 });
        self.chan3(0x002d, rev.kind as f32);
        self.chan3(0x002e, rev.pre_delay_ms as f32);
        self.chan3(0x002f, rev.low_cut_hz as f32);
        self.chan3(0x0030, rev.high_cut_hz as f32);
        self.chan3(0x0031, rev.attack_ms as f32);
        self.chan3(0x0032, rev.hold_ms as f32);
        self.chan3(0x0033, rev.release_ms as f32);
        self.chan3(0x0034, rev.room_scale);
        self.chan3(0x0035, rev.reverb_time_ds as f32 / 10.0);
        self.chan3(0x0036, rev.high_damp_hz as f32);
        self.chan3(0x0037, rev.smoothness as f32);
        self.chan3(0x0038, rev.volume_db);
        self.chan3(0x0039, rev.width);
    }

    fn emit_echo(&mut self, echo: &totalcontrol_core::Echo) {
        self.chan3(0x003a, if echo.on { 1.0 } else { 0.0 });
        self.chan3(0x003b, echo.kind as f32);
        self.chan3(0x003c, echo.delay_ms as f32);
        self.chan3(0x003d, echo.feedback as f32);
        self.chan3(0x003e, match echo.high_cut { 1 => 16000.0, 2 => 12000.0, 3 => 8000.0, 4 => 4000.0, 5 => 2000.0, _ => 0.0 });
        self.chan3(0x003f, echo.volume_db);
        self.chan3(0x0040, echo.width);
    }
}

use totalcontrol_core::channel::EqBandType;
use totalcontrol_core::channel::Sensitivity;
use totalcontrol_core::RmeDevice;

use totalcontrol_core::channel::InputEq;
use totalcontrol_core::{
    ChannelId, DeviceSettings, Dynamics, Echo, Error, InputChannel, InputLevel, OutputChannel,
    PlaybackChannel, Reverb, TalkbackConfig,
};

use totalcontrol_link::payload::{
    block3_record, cell_level_record, cell_record, channel_record, fader_record,
};

impl RmeDevice for Recorder {
    fn model_name(&self) -> &str { self.inner.model_name() }
    fn input_sync_status(&self) -> [Option<totalcontrol_core::InputSyncState>; 3] { self.inner.input_sync_status() }
    fn output_pair_count(&self) -> usize { self.inner.output_pair_count() }
    fn open() -> Result<Self, Error> { Ok(Self::new("Fireface UCX")) }
    fn inputs(&self) -> &[InputChannel] { self.inner.inputs() }
    fn inputs_mut(&mut self) -> &mut [InputChannel] { self.inner.inputs_mut() }
    fn playbacks(&self) -> &[PlaybackChannel] { self.inner.playbacks() }
    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] { self.inner.playbacks_mut() }
    fn outputs(&self) -> &[OutputChannel] { self.inner.outputs() }
    fn outputs_mut(&mut self) -> &mut [OutputChannel] { self.inner.outputs_mut() }
    fn settings(&self) -> &DeviceSettings { self.inner.settings() }
    fn settings_mut(&mut self) -> &mut DeviceSettings { self.inner.settings_mut() }
    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> { self.inner.volume(channel, output) }
    fn matrix_blocks_for_pair(&self, pair: usize) -> [usize; 2] { self.inner.matrix_blocks_for_pair(pair) }
    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> { self.inner.pan(channel, output) }
    fn mute(&self, channel: ChannelId) -> Result<bool, Error> { self.inner.mute(channel) }
    fn solo(&self, channel: ChannelId) -> Result<bool, Error> { self.inner.solo(channel) }
    fn capture_scene(&self) -> Scene { self.inner.capture_scene() }
    fn poll_events(&mut self) -> Result<(), Error> { self.inner.poll_events() }
    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        self.audio("word_clock_single_speed", on);
        self.inner.set_word_clock_single_speed(on)
    }
    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        self.audio("word_clock_termination", on);
        self.inner.set_word_clock_termination(on)
    }
    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        self.audio("spdif_professional", on);
        self.inner.set_spdif_professional(on)
    }
    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_in_ref", code);
        self.inner.set_line_in_ref(code)
    }
    fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_in_ref_58", code);
        self.inner.set_line_in_ref_58(code)
    }
    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_out_ref", code);
        self.inner.set_line_out_ref(code)
    }
    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("phones_ref", code);
        self.inner.set_phones_ref(code)
    }
    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error> {
        self.inner.set_volume(channel, output, volume)
    }
    fn clear_all_routings(&mut self) {
        self.actions.push(RecorderAction::ResetCode(1000));
        self.inner.clear_all_routings()
    }
    fn set_matrix_cell(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_matrix_cell(channel, block, gain)
    }
    fn set_split_source_fader(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_split_source_fader(channel, block, gain)
    }
    fn set_matrix_coefficient(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_matrix_coefficient(channel, block, gain)
    }
    fn set_pair_block_balance(&mut self, channel: ChannelId, block: usize, balance: i8) -> Result<(), Error> {
        { if let Some(r) = cell_pan(channel, block, balance as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_pair_block_balance(channel, block, balance)
    }
    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        { if let Some(r) = cell_pan(channel, output * 2, pan as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_pan(channel, output, pan)
    }
    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        self.inner.set_mute(channel, mute)
    }
    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        self.inner.set_solo(channel, solo)
    }
    fn set_solo_at(&mut self, channel: ChannelId, pair: usize, solo: bool) -> Result<(), Error> {
        { if let Some(r) = cell_flags(channel, pair * 2, if solo { 64.0 } else { 0.0 }) { self.records.push(r); } }
        self.inner.set_solo_at(channel, pair, solo)
    }
    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000d, on);
        self.inner.set_phantom(idx, on)
    }
    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0014, on);
        self.inner.set_pad(idx, on)
    }
    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000e, on);
        self.inner.set_instrument(idx, on)
    }
    fn set_input_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000e, on);
        self.inner.set_input_instrument(idx, on)
    }
    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.chan(0, idx, 0x0005, gain as f32);
        self.inner.set_gain(idx, gain)
    }
    fn set_input_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000d, on);
        self.inner.set_input_phantom(idx, on)
    }
    fn set_input_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0014, on);
        self.inner.set_input_pad(idx, on)
    }
    fn set_input_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.chan(0, idx, 0x0005, gain as f32);
        self.inner.set_input_gain(idx, gain)
    }
    fn set_input_level(&mut self, idx: usize, level: InputLevel) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, level.code() as f32);
        self.inner.set_input_level(idx, level)
    }
    fn set_autoset(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0010, on);
        self.inner.set_autoset(idx, on)
    }
    fn set_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.emit_dynamics(b, i, dynamics); }
        self.inner.set_dynamics(channel, dynamics)
    }
    fn set_reverb(&mut self, reverb: &Reverb) -> Result<(), Error> {
        self.emit_reverb(reverb);
        self.inner.set_reverb(reverb)
    }
    fn set_echo(&mut self, echo: &Echo) -> Result<(), Error> {
        self.emit_echo(echo);
        self.inner.set_echo(echo)
    }
    fn set_fx_return(&mut self, output: usize, db: f32) -> Result<(), Error> {
        self.chan(2, output, 0x0003, db);
        self.inner.set_fx_return(output, db)
    }
    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.audio("pitch_percent", pitch_percent);
        self.inner.set_pitch(pitch_percent)
    }
    fn write_pitch_clock(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.audio("pitch_percent", pitch_percent);
        self.inner.write_pitch_clock(pitch_percent)
    }
    fn store_pitch_setting(&mut self, pitch_percent: f32) {
        self.audio("pitch_percent", pitch_percent);
        self.inner.store_pitch_setting(pitch_percent)
    }
    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        self.audio("sample_rate", rate);
        self.inner.set_sample_rate(rate)
    }
    fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        self.audio("sample_rate", rate);
        self.inner.set_sample_rate_idle(rate)
    }
    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, out, 0x000c, on);
        self.inner.set_loopback(out, on)
    }
    fn set_loopback_channel(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, channel, 0x000c, on);
        self.inner.set_loopback_channel(channel, on)
    }
    fn set_ms_proc(&mut self, on: bool) -> Result<(), Error> {
        self.inner.set_ms_proc(on)
    }
    fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000f, on);
        self.inner.set_input_record(idx, on)
    }
    fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0008, on);
        self.inner.set_input_ms_proc(idx, on)
    }
    fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(1, idx, 0x0008, on);
        self.inner.set_playback_ms_proc(idx, on)
    }
    fn set_an12(&mut self, on: bool) -> Result<(), Error> {
        self.audio("an12", on);
        self.inner.set_an12(on)
    }
    fn set_dim(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x001a, if on { 1.0 } else { 0.0 });
        self.inner.set_dim(on)
    }
    fn set_dim_with(&mut self, on: bool, amount_db: f32) -> Result<(), Error> {
        self.chan3(0x001a, if on { 1.0 } else { 0.0 });
        self.chan3(0x001b, amount_db);
        self.inner.set_dim_with(on, amount_db)
    }
    fn set_main_recall(&mut self, db: f32) -> Result<(), Error> {
        self.chan3(0x001f, db);
        self.inner.set_main_recall(db)
    }
    fn set_main_out(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.chan3(0x0011, pair.map(|p| (p * 2) as f32).unwrap_or(-1.0));
        self.inner.set_main_out(pair)
    }
    fn set_main_out_b(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.chan3(0x0012, pair.map(|p| (p * 2) as f32).unwrap_or(-1.0));
        self.inner.set_main_out_b(pair)
    }
    fn set_mute_fx(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0020, if on { 1.0 } else { 0.0 });
        self.inner.set_mute_fx(on)
    }
    fn set_external_input(&mut self, on: bool, source: Option<usize>, gain_db: f32) -> Result<(), Error> {
        self.chan3(0x0024, if on { 1.0 } else { 0.0 });
        self.chan3(0x0025, source.map(|s| s as f32).unwrap_or(-1.0));
        self.chan3(0x0026, gain_db);
        self.inner.set_external_input(on, source, gain_db)
    }
    fn set_cue_target(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.chan3(0x0019, pair.map(|p| (p + 1) as f32).unwrap_or(0.0));
        self.inner.set_cue_target(pair)
    }
    fn set_pfl(&mut self, channel: ChannelId, on: bool) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan_on(b, i, 0x000a, on); }
        self.inner.set_pfl(channel, on)
    }
    fn clear_pfl_except(&mut self, keep: ChannelId) {
        let _ = keep;
        self.inner.clear_pfl_except(keep)
    }

    fn set_pfl_mode(&mut self, pfl: bool, exclusive: bool) -> Result<(), Error> {
        self.chan3(0x0023, if pfl { 1.0 } else { 0.0 });
        self.chan3(0x0041, if exclusive { 1.0 } else { 0.0 });
        self.inner.set_pfl_mode(pfl, exclusive)
    }
    fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0027, if on { 1.0 } else { 0.0 });
        self.inner.set_talkback(on)
    }
    fn set_talkback_with(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        self.chan3(0x0027, if on { 1.0 } else { 0.0 });
        self.chan3(0x0028, config.source.map(|s| s as f32).unwrap_or(-1.0));
        self.chan3(0x002a, config.dim_db);
        self.inner.set_talkback_with(on, config)
    }
    fn set_speaker_b(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0017, if on { 1.0 } else { 0.0 });
        self.inner.set_speaker_b(on)
    }
    fn set_mono(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0022, if on { 1.0 } else { 0.0 });
        self.inner.set_mono(on)
    }
    fn set_speaker_b_linked(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0010, if on { 1.0 } else { 0.0 });
        self.inner.set_speaker_b_linked(on)
    }
    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        self.audio("eq_for_record", on);
        self.inner.set_eq_for_record(on)
    }
    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.audio("optical_out_spdif", spdif);
        self.inner.set_optical_out_format(spdif)
    }
    fn set_cue(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, channel, 0x000a, on);
        self.inner.set_cue(channel, on)
    }
    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        self.audio("input_link", linked);
        self.inner.set_input_link(linked)
    }
    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(2, pair * 2, 0x0000, linked);
        self.inner.set_output_linked(pair, linked)
    }
    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        self.records.push(fader_record((pair * 2 + which) as u8, 0, db_of(volume)));
        self.inner.set_output_volume(pair, which, volume)
    }
    fn write_full_mixer(&mut self) -> Result<(), Error> {
        self.inner.write_full_mixer()
    }
    fn set_output_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(2, pair * 2 + which, 0x0002, mute);
        self.inner.set_output_mute(pair, which, mute)
    }
    fn set_output_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        self.inner.set_output_solo(pair, which, solo)
    }
    fn apply_input_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        self.emit_eq(0, idx, eq);
        self.inner.apply_input_eq(idx, eq)
    }
    fn set_input_pair_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(0, pair * 2, 0x0000, linked);
        self.inner.set_input_pair_linked(pair, linked)
    }
    fn set_input_volume(&mut self, pair: usize, which: usize, output: usize, volume: f32) -> Result<(), Error> {
        self.records.push(cell_level_record((output * 2 + which) as u8, (pair * 2 + which) as u8, false, db_of(volume)));
        self.inner.set_input_volume(pair, which, output, volume)
    }
    fn set_input_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        self.records.push(cell_record((output * 2) as u8, (pair * 2) as u8, false, 1, balance as f32 / 100.0));
        self.inner.set_input_balance(pair, output, balance)
    }
    fn set_input_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(0, pair * 2 + which, 0x0002, mute);
        self.inner.set_input_mute(pair, which, mute)
    }
    fn set_input_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        self.inner.set_input_solo(pair, which, solo)
    }
    fn set_playback_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(1, pair * 2, 0x0000, linked);
        self.inner.set_playback_linked(pair, linked)
    }
    fn set_playback_volume(&mut self, pair: usize, which: usize, output: usize, volume: f32) -> Result<(), Error> {
        self.records.push(cell_level_record((output * 2 + which) as u8, (pair * 2 + which) as u8, true, db_of(volume)));
        self.inner.set_playback_volume(pair, which, output, volume)
    }
    fn set_playback_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        self.records.push(cell_record((output * 2) as u8, (pair * 2) as u8, true, 1, balance as f32 / 100.0));
        self.inner.set_playback_balance(pair, output, balance)
    }
    fn set_playback_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(1, pair * 2 + which, 0x0002, mute);
        self.inner.set_playback_mute(pair, which, mute)
    }
    fn set_playback_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        self.inner.set_playback_solo(pair, which, solo)
    }
    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.actions.push(RecorderAction::Trim { block: b, index: i, db }); }
        self.inner.set_trim(channel, db)
    }
    fn set_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0007, invert);
        self.inner.set_phase(idx, invert)
    }
    fn set_input_phase_right(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.inner.set_input_phase_right(idx, invert)
    }
    fn set_input_gain_right(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.inner.set_input_gain_right(idx, gain)
    }
    fn set_output_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.chan_on(2, idx, 0x0007, invert);
        self.inner.set_output_phase(idx, invert)
    }
    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        self.chan(2, output, 0x0011, if on { self.inner.settings().talk_channel.map(|c| c as f32).unwrap_or(0.0) } else { -1.0 });
        self.inner.set_talkback_receive(output, on)
    }
    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, idx, 0x0012, on);
        self.inner.set_no_trim(idx, on)
    }
    fn set_fx_send(&mut self, db: f32) -> Result<(), Error> {
        self.inner.set_fx_send(db)
    }
    fn set_channel_fx_send(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan(b, i, 0x000b, if db <= -65.0 { -300.0 } else { db }); }
        self.inner.set_channel_fx_send(channel, db)
    }
    fn set_stereo_split(&mut self, pb: usize, split: bool) -> Result<(), Error> {
        self.chan_on(1, pb, 0x0000, !split);
        self.inner.set_stereo_split(pb, split)
    }
    fn set_width(&mut self, width: f32) -> Result<(), Error> {
        self.audio("width", width);
        self.inner.set_width(width)
    }
    fn set_channel_width(&mut self, channel: ChannelId, width: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan(b, i, 0x0009, width); }
        self.inner.set_channel_width(channel, width)
    }
    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, raw as f32);
        self.inner.set_ref_level(idx, raw)
    }
    fn set_eq_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0016, on);
        self.inner.set_eq_enabled(idx, on)
    }
    fn set_eq_band_type(&mut self, idx: usize, band: usize, band_type: EqBandType) -> Result<(), Error> {
        { match band.min(2) {
            0 => self.chan(0, idx, 0x0022, if matches!(band_type, EqBandType::LowShelf) { 1.0 } else { 0.0 }),
            _ => self.chan(0, idx, 0x0023, match band_type { EqBandType::HighShelf => 1.0, EqBandType::LowPass => 2.0, _ => 0.0 }),
        } }
        self.inner.set_eq_band_type(idx, band, band_type)
    }
    fn set_eq_band_freq(&mut self, idx: usize, band: usize, freq_hz: u16) -> Result<(), Error> {
        { let p = [0x0019u16,0x001cu16,0x001fu16][band.min(2)]; self.chan(0, idx, p, freq_hz as f32); }
        self.inner.set_eq_band_freq(idx, band, freq_hz)
    }
    fn set_eq_band_q(&mut self, idx: usize, band: usize, q: f32) -> Result<(), Error> {
        { let p = [0x001au16,0x001du16,0x0020u16][band.min(2)]; self.chan(0, idx, p, q); }
        self.inner.set_eq_band_q(idx, band, q)
    }
    fn set_eq_band_gain(&mut self, idx: usize, band: usize, gain_db: f32) -> Result<(), Error> {
        { let p = [0x001bu16,0x001eu16,0x0021u16][band.min(2)]; self.chan(0, idx, p, gain_db); }
        self.inner.set_eq_band_gain(idx, band, gain_db)
    }
    fn set_eq_low_cut_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0015, on);
        self.inner.set_eq_low_cut_enabled(idx, on)
    }
    fn set_eq_low_cut_freq(&mut self, idx: usize, freq_hz: u16) -> Result<(), Error> {
        self.chan(0, idx, 0x0018, freq_hz as f32);
        self.inner.set_eq_low_cut_freq(idx, freq_hz)
    }
    fn set_eq_low_cut_slope(&mut self, idx: usize, slope_db_oct: u8) -> Result<(), Error> {
        self.chan(0, idx, 0x0017, (slope_db_oct as f32 / 6.0 - 1.0).max(0.0));
        self.inner.set_eq_low_cut_slope(idx, slope_db_oct)
    }
    fn set_output_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        self.emit_eq(2, idx, eq);
        self.inner.set_output_eq(idx, eq)
    }
    fn set_sensitivity(&mut self, idx: usize, sensitivity: Sensitivity) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, match sensitivity { Sensitivity::Minus10dBV => 0.0, Sensitivity::Plus4dBu => 1.0 });
        self.inner.set_sensitivity(idx, sensitivity)
    }
    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        self.audio("clock_source", source);
        self.inner.set_clock_source(source)
    }
    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error> {
        self.actions.push(RecorderAction::Scene(Box::new(scene.clone())));
        self.inner.apply_scene(scene)
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A typed scene as the blob_hex parameter of apply_scene_records.
pub fn scene_blob_hex(scene: &Scene) -> String {
    let records = totalcontrol_link::unproject::scene_to_records(scene);
    hex_encode(&totalcontrol_link::record::encode_records(&records))
}


#[cfg(test)]
mod tests {
    use super::*;
    use totalcontrol_core::RmeDevice;

    #[test]
    fn recorder_translates_setters_to_records() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_phantom(0, true).unwrap();
        rec.set_input_pair_linked(1, false).unwrap();
        let mut handle = DeviceHandle::LinkRecorder(rec);
        // A closure through the recorder device handle records too.
        handle.set_autoset(1, true).unwrap();
        let DeviceHandle::LinkRecorder(rec) = handle else { panic!("recorder") };
        assert_eq!(rec.records.len(), 3);
        assert_eq!(rec.records[0], totalcontrol_link::payload::channel_record(0, 0, 0x000d, 1.0));
        assert_eq!(rec.records[1], totalcontrol_link::payload::channel_record(0, 2, 0x0000, 0.0));
        assert_eq!(rec.records[2], totalcontrol_link::payload::channel_record(0, 1, 0x0010, 1.0));
    }
}
