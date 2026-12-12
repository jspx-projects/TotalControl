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
    "Connected to TCS — faders and mutes are live. Other controls arrive in slice 3.";

struct Shared {
    scene: Scene,
    generation: u64,
    seen: u64,
    connected: bool,
    notice: Option<String>,
}

pub struct LinkHandle {
    shared: Arc<Mutex<Shared>>,
}

pub struct LinkInit {
    pub device: DeviceHandle,
    pub handle: LinkHandle,
}

impl LinkHandle {
    /// The next published scene, if the session thread moved since the
    /// last pull: (scene, connected, one-shot notice).
    pub fn take_update(&self) -> Option<(Scene, bool, Option<String>)> {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation == shared.seen && shared.notice.is_none() {
            return None;
        }
        shared.seen = shared.generation;
        Some((shared.scene.clone(), shared.connected, shared.notice.take()))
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
    let handle = LinkHandle { shared: Arc::clone(&shared) };
    let owned_path = path.to_path_buf();
    std::thread::spawn(move || {
        session_loop(owned_path, session, records, model, shared, meters, inbox);
    });
    Ok(LinkInit { device, handle })
}

fn publish(shared: &Arc<Mutex<Shared>>, model: &str, records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>) {
    let list: Vec<Record> = records.iter().map(|(k, v)| (*k, *v)).collect();
    let scene = totalcontrol_link::project::records_to_scene(model, &list);
    let mut shared = shared.lock().unwrap();
    shared.scene = scene;
    shared.generation += 1;
    shared.connected = true;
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
) {
    let mut writes = WriteState::default();
    loop {
        drain_writes(&inbox, &session, &shared, &mut writes);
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
) {
    use crate::device_service::Command;
    let commands = inbox.drain();
    if commands.is_empty() {
        return;
    }
    let mut records: Vec<totalcontrol_link::record::Record> = Vec::new();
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
            Command::Run(_) => {
                note_once(shared, state, "Other controls arrive in slice 3.");
            }
            Command::Stop => {}
        }
    }
    if records.is_empty() {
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
    let _ = session.send_set_batch(&records, state.next_request, state.gesture_id, false);
}

fn note_once(shared: &Arc<Mutex<Shared>>, state: &mut WriteState, message: &str) {
    if !state.noticed_drop {
        state.noticed_drop = true;
        shared.lock().unwrap().notice = Some(message.to_string());
    }
}
