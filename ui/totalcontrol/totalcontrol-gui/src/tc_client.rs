//! The GUI's TC client (CLIENT-SPEC): one TCS connection.  The
//! session thread maintains the served record set, projects it to
//! the typed model, and publishes scene generations the Tick
//! handler pulls into the Mirror.  Meter frames write the shared
//! meter bus.  Mirror writes drain from the command inbox and go
//! to TCS as record batches.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use totalcontrol_core::profile::ProfileId;
use totalcontrol_core::{ChannelId, MockDevice, Scene};
use totalcontrol_link::client::{ClientEvent, Session};
use totalcontrol_link::payload::Hello;
use totalcontrol_link::record::Record;

pub use totalcontrol_link::{Recorder, RecorderAction};

use crate::app::DeviceHandle;
use crate::device_service::{Mirror, Snapshot};

pub const READ_ONLY_NOTICE: &str =
    "Connected to TCS — mixer controls are live. Settings and dialogs arrive in slice 4.";

/// Meter frame rate this client asks TCS for.  The device publishes
/// its meter banks at about 30 Hz per bank, so 30 Hz sampling keeps
/// the client's peak readings at the device's own cadence; the link
/// default of 15 Hz could miss a transient between polls.
const CLIENT_METER_HZ: u32 = 30;

/// One handshake hello at this client's meter rate.
fn hello() -> Hello {
    let mut hello = Hello::new(instance_id());
    hello.meter_hz = CLIENT_METER_HZ;
    hello
}

/// The served model's measured ballistics, by exact profile id.
/// Only the UC profiles have their own measurement; every other
/// served model uses the UCX reference, matching the direct
/// backend's choice. An older peer that served no profile id
/// resolves by exact model name through the core profile table.
fn ballistics_for_profile(
    profile: Option<ProfileId>,
    model: &str,
) -> crate::widgets::fader::MeterBallistics {
    use crate::widgets::fader::MeterBallistics;
    let id = match profile {
        Some(id) => Some(id),
        None => totalcontrol_core::profiles::by_model_name(model).map(|row| row.id),
    };
    match id {
        Some(ProfileId::UcPc | ProfileId::UcAp) => MeterBallistics::TOTALMIX_UC,
        _ => MeterBallistics::TOTALMIX_REFERENCE,
    }
}

/// The served profile id from one handshake ack, when the peer
/// served one. Older peers omit it and classification falls back
/// to the model name.
fn ack_profile(ack: &totalcontrol_link::payload::HelloAck) -> Option<ProfileId> {
    ack.device
        .profile_id
        .as_deref()
        .and_then(ProfileId::from_label)
}

/// The served model name and profile id from one handshake ack.
/// An ack with neither a model nor a profile id is the
/// pre-handshake placeholder case; it keeps the legacy UCX
/// placeholder so the bootstrap mirror has a topology.
fn ack_model_profile(
    ack: &totalcontrol_link::payload::HelloAck,
) -> (String, Option<ProfileId>) {
    let profile = ack_profile(ack);
    let model = if !ack.device.model.is_empty() {
        ack.device.model.clone()
    } else if let Some(id) = profile {
        totalcontrol_core::profiles::profile(id).model_name.to_string()
    } else {
        "Fireface UCX".to_string()
    };
    (model, profile)
}

/// Served group membership masks by leaf address.
///
/// Source channels carry one flag word per destination row; outputs carry
/// one fader property leaf (channel-wide).  The flat member lists in
/// `TcClientUpdate` remain the union projection for backward compatibility;
/// the per-destination view is what the GUI uses to show and edit membership
/// at the selected submix.
#[derive(Clone, Debug, Default)]
pub struct ServedGroupMasks {
    pub cells: std::collections::HashMap<(ChannelId, u8), u32>,
    pub outputs: std::collections::HashMap<ChannelId, u32>,
}

impl ServedGroupMasks {
    pub fn mask(&self, channel: ChannelId, dest: u8) -> u32 {
        match channel {
            ChannelId::Output(_) => {
                self.outputs.get(&channel).copied().unwrap_or(0)
            }
            ChannelId::Input(_) | ChannelId::Playback(_) => {
                self.cells.get(&(channel, dest)).copied().unwrap_or(0)
            }
        }
    }
}

struct Shared {
    scene: Scene,
    generation: u64,
    seen: u64,
    connected: bool,
    notice: Option<String>,
    pending_export: Option<String>,
    settings: std::collections::HashMap<String, (u64, serde_json::Value)>,
    engine: Option<serde_json::Value>,
    logs: Vec<(String, String)>,
    dialog: Option<(u64, String, serde_json::Value)>,
    snapshot_names: [String; 8],
    /// The sixteen EQ preset names from the served block-5 buffers
    /// (base `0x0080`); a slot with no served name reads as its
    /// default label.
    eq_preset_names: [String; 16],
    /// The sixteen Dynamics preset names from the served block-5
    /// buffers (base `0x0090`); a slot with no served name reads as
    /// its default label.
    dyn_preset_names: [String; 16],
    /// Present units plus the mock entry, as last reported by TCS.
    units: Vec<totalcontrol_link::payload::DeviceIdentity>,
    served: Option<totalcontrol_link::payload::DeviceIdentity>,
    /// Served-unit identity from the latest handshake. Replaces the
    /// placeholder mock-profile info once TCS answers.
    info: Option<crate::device_service::DeviceInfo>,
    /// TCS endpoint from the latest handshake, for the title.
    endpoint: Option<String>,
    /// Served current-submix destination byte (block-5 0x0032):
    /// 0 = Main, else 2 + display pair * 2 + side.
    current_submix: Option<u8>,
    /// Fader group memberships and links from served masks/flags.
    groups_fader: ([Vec<ChannelId>; 4], [bool; 4]),
    /// Mute group memberships and links from served masks/flags.
    groups_mute: ([Vec<ChannelId>; 4], [bool; 4]),
    /// Solo group memberships and links from served masks/flags.
    groups_solo: ([Vec<ChannelId>; 4], [bool; 4]),
    /// Free (shift-click) fader group members and gate.
    free_group: (Vec<ChannelId>, bool),
    /// Per-destination membership masks from the served flag leaves.
    group_masks: ServedGroupMasks,
    /// Mute/Solo Global master enable flags (block-3 0x0001/0x0002).
    /// Engaged from the first frame.
    global_masters: (bool, bool),
    /// Channels whose served hide state (0x0030) is hidden.
    hidden_channels: Vec<ChannelId>,
    /// Layout slots with any served mask bit (0x0033) set.
    layout_occupied: [bool; 6],
    /// Served current snapshot slot (block-3 0x0000), one-based;
    /// `None` until a snapshot is stored or recalled on the server.
    snapshot_current: Option<u8>,
    /// The six layout slot names from the served block-5 buffers.
    layout_names: [String; 6],
    /// Host-only channel trims (status plane): the non-zero trims as
    /// (channel, dB). Absence means trim 0.
    channel_trims: Vec<(ChannelId, f32)>,
    /// Server-computed snapshot dirty flag (status plane).
    snapshot_dirty: bool,
    /// The layout slot last recalled by the server (1-based, status
    /// plane; 0 = none this session).
    layout_current: u8,
    /// The remembered preset-menu selections (status plane):
    /// (channel, family is EQ, sub is Factory, zero-based slot).
    preset_selected: Vec<(ChannelId, bool, bool, usize)>,
    /// The per-channel controller-visibility masks (status
    /// plane): `(channel, mask)` non-default entries, or `None`
    /// while TCS holds no published document (the key stays
    /// absent until a GUI first publishes one).
    channel_visibility: Option<Vec<(ChannelId, u16)>>,
    /// Channels in a TCS-run surface window (status plane): the
    /// flattened union of every instance window TCS publishes.
    /// Painted with the remote tint like a GUI-local window.
    surface_windows: Vec<ChannelId>,
    // The snapshot load preferences are GUI-local presentation
    // state. They never ride the status plane.
}

pub enum Outbound {
    Action { name: String, params: serde_json::Value },
    SettingsGet { page: String },
    SettingsSet { page: String, change: serde_json::Value },
    DialogAccept(u64),
    DialogAnswer { id: u64, choice: String },
    RenameSnapshot { slot: usize, name: String },
    RenameLayout { slot: usize, name: String },
    RenameEqPreset { slot: usize, name: String },
    RenameDynPreset { slot: usize, name: String },
}

pub struct TcClientUpdate {
    pub scene: Scene,
    pub connected: bool,
    pub notice: Option<String>,
    pub settings: std::collections::HashMap<String, (u64, serde_json::Value)>,
    pub engine: Option<serde_json::Value>,
    pub logs: Vec<(String, String)>,
    pub dialog: Option<(u64, String, serde_json::Value)>,
    pub snapshot_names: [String; 8],
    /// The sixteen EQ preset names from the served block-5
    /// buffers (base `0x0080`).
    pub eq_preset_names: [String; 16],
    /// The sixteen Dynamics preset names from the served block-5
    /// buffers (base `0x0090`).
    pub dyn_preset_names: [String; 16],
    pub units: Vec<totalcontrol_link::payload::DeviceIdentity>,
    pub served: Option<totalcontrol_link::payload::DeviceIdentity>,
    pub info: Option<crate::device_service::DeviceInfo>,
    pub endpoint: Option<String>,
    pub current_submix: Option<u8>,
    pub groups_fader: ([Vec<ChannelId>; 4], [bool; 4]),
    pub groups_mute: ([Vec<ChannelId>; 4], [bool; 4]),
    pub groups_solo: ([Vec<ChannelId>; 4], [bool; 4]),
    pub free_group: (Vec<ChannelId>, bool),
    pub group_masks: ServedGroupMasks,
    pub global_masters: (bool, bool),
    pub hidden_channels: Vec<ChannelId>,
    pub layout_occupied: [bool; 6],
    /// Served current snapshot slot (block-3 0x0000), one-based.
    pub snapshot_current: Option<u8>,
    /// The six layout slot names from the served block-5 buffers.
    pub layout_names: [String; 6],
    /// Host-only channel trims (status plane): non-zero (channel, dB).
    pub channel_trims: Vec<(ChannelId, f32)>,
    /// Server-computed snapshot dirty flag (status plane).
    pub snapshot_dirty: bool,
    /// The layout slot last recalled by the server (1-based, status
    /// plane; 0 = none this session).
    pub layout_current: u8,
    /// The remembered preset-menu selections (status plane):
    /// (channel, family is EQ, sub is Factory, zero-based slot).
    /// TCS-state: the server list is authoritative for every GUI.
    pub preset_selected: Vec<(ChannelId, bool, bool, usize)>,
    /// The per-channel controller-visibility masks (status
    /// plane): `None` until a GUI publishes a document to TCS;
    /// once published (even empty) the server list is
    /// authoritative for every linked GUI.
    pub channel_visibility: Option<Vec<(ChannelId, u16)>>,
    /// Channels in a TCS-run surface window (status plane),
    /// flattened across instances. Empty in standalone mode.
    pub surface_windows: Vec<ChannelId>,
}

pub struct TcClientHandle {
    shared: Arc<Mutex<Shared>>,
    action_tx: std::sync::mpsc::Sender<Outbound>,
}

pub struct TcClientInit {
    pub device: DeviceHandle,
    pub handle: TcClientHandle,
}

impl TcClientHandle {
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

    pub fn rename_layout(&self, slot: usize, name: &str) {
        let _ = self
            .action_tx
            .send(Outbound::RenameLayout { slot, name: name.to_string() });
    }

    pub fn rename_eq_preset(&self, slot: usize, name: &str) {
        let _ = self
            .action_tx
            .send(Outbound::RenameEqPreset { slot, name: name.to_string() });
    }

    pub fn rename_dyn_preset(&self, slot: usize, name: &str) {
        let _ = self
            .action_tx
            .send(Outbound::RenameDynPreset { slot, name: name.to_string() });
    }

    /// Take a completed scene export document, if one arrived.
    pub fn take_export(&self) -> Option<String> {
        self.shared.lock().unwrap().pending_export.take()
    }

    /// Whether the session thread published since the last pull.
    /// The Tick subscription consults this to stay fast while remote
    /// changes stream in; without it, a TM-origin drag is pulled at
    /// readout pace and the faders lag far behind the device.
    pub fn has_pending_update(&self) -> bool {
        let shared = self.shared.lock().unwrap();
        shared.generation != shared.seen
    }

    /// The next published state, if the session thread moved since the
    /// last pull.
    pub fn take_update(&self) -> Option<TcClientUpdate> {
        let mut shared = self.shared.lock().unwrap();
        if shared.generation == shared.seen && shared.notice.is_none() {
            return None;
        }
        shared.seen = shared.generation;
        Some(TcClientUpdate {
            scene: shared.scene.clone(),
            connected: shared.connected,
            notice: shared.notice.take(),
            settings: shared.settings.clone(),
            engine: shared.engine.clone(),
            logs: std::mem::take(&mut shared.logs),
            dialog: shared.dialog.clone(),
            snapshot_names: shared.snapshot_names.clone(),
            eq_preset_names: shared.eq_preset_names.clone(),
            dyn_preset_names: shared.dyn_preset_names.clone(),
            units: shared.units.clone(),
            served: shared.served.clone(),
            info: shared.info.clone(),
            endpoint: shared.endpoint.clone(),
            current_submix: shared.current_submix,
            groups_fader: shared.groups_fader.clone(),
            groups_mute: shared.groups_mute.clone(),
            groups_solo: shared.groups_solo.clone(),
            free_group: shared.free_group.clone(),
            group_masks: shared.group_masks.clone(),
            global_masters: shared.global_masters,
            hidden_channels: shared.hidden_channels.clone(),
            layout_occupied: shared.layout_occupied,
            snapshot_current: shared.snapshot_current,
            layout_names: shared.layout_names.clone(),
            channel_trims: shared.channel_trims.clone(),
            snapshot_dirty: shared.snapshot_dirty,
            layout_current: shared.layout_current,
            preset_selected: shared.preset_selected.clone(),
            channel_visibility: shared.channel_visibility.clone(),
            surface_windows: shared.surface_windows.clone(),
        })
    }
}

fn instance_id() -> String {
    // One id per process, stable across reconnects.
    // The server dedupes retries by (instance id, request id).
    static INSTANCE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE_ID
        .get_or_init(|| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            format!("gui-{}-{}", std::process::id(), now.as_micros())
        })
        .clone()
}

/// The mock topology source for one served unit: by exact profile
/// id when the peer served one, else by exact model name. An
/// older peer (no profile id) keeps the model-name law.
fn mock_handle_for(model: &str, profile: Option<ProfileId>) -> DeviceHandle {
    match profile {
        Some(id) => match MockDevice::open_for_profile(id) {
            Ok(m) => DeviceHandle::Mock(m),
            Err(e) => {
                log::warn!(
                    "tc_client: mock profile for served profile {id:?} failed ({e}); \
                     using the default mock topology"
                );
                DeviceHandle::open_mock()
            }
        },
        None => mock_handle(model),
    }
}

fn mock_handle(model: &str) -> DeviceHandle {
    let canonical = model.strip_suffix(" (mock)").unwrap_or(model);
    // Exact profile dispatch (generic-audit B4): one table in core
    // (`profiles::by_model_name`) replaces the duplicated string
    // match and its substring fallback. An unknown served model
    // has no honest topology; keep the env/default mock fallback,
    // but say so in the log instead of silently taking UC.
    match MockDevice::open_for_model(canonical) {
        Some(Ok(m)) => DeviceHandle::Mock(m),
        Some(Err(e)) => {
            log::warn!(
                "tc_client: mock profile for served model {canonical:?} failed ({e}); \
                 using the default mock topology"
            );
            DeviceHandle::open_mock()
        }
        None => {
            log::warn!(
                "tc_client: no mock profile for served model {canonical:?}; \
                 using the default mock topology"
            );
            DeviceHandle::open_mock()
        }
    }
}

fn connect_session(target: &str, hello: Hello) -> Result<Session, String> {
    if let Some(addr) = target.strip_prefix("tcp://") {
        let token = std::env::var("TOTALCONTROL_LINK_TOKEN").ok();
        let mut hello = hello;
        if token.is_some() {
            hello.user_name = Some(
                std::env::var("TOTALCONTROL_LINK_USER").unwrap_or_else(|_| "local".into()),
            );
        }
        Session::connect_tcp(addr, hello, token.as_deref())
    } else {
        Session::connect_unix(Path::new(target), hello)
    }
}

/// One handshake against TCS at `target`: connect and HelloAck. The
/// first snapshot is not waited for here: it arrives as an event on
/// the session loop, which also handles a startup mismatch dialog
/// offer. Waiting here would discard every non-snapshot event that
/// arrives during the wait, including the dialog offer itself. A
/// startup mismatch withholds the snapshot server-side; the session
/// loop applies it when the question resolves.
fn connect_raw(
    target: &str,
) -> Result<
    (
        Session,
        totalcontrol_link::payload::HelloAck,
        BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
        String,
        Option<ProfileId>,
    ),
    String,
> {
    let mut last_err = String::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut session, hello_ack) = loop {
        let hello = hello();
        match connect_session(target, hello) {
            Ok(s) => {
                let ack = s.hello_ack.clone();
                break (s, ack);
            }
            Err(e) => {
                last_err = e;
                if Instant::now() >= deadline {
                    return Err(format!("cannot connect to TCS link {target}: {last_err}"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let (model, profile) = ack_model_profile(&hello_ack);
    // No synchronous snapshot wait: the session loop consumes the
    // snapshot (and any dialog offer) from the event channel.
    let records: BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value> =
        BTreeMap::new();
    Ok((session, hello_ack, records, model, profile))
}

/// Served-unit identity for the mirror: topology from the mock
/// profile for `model`, identity from the HelloAck.
fn served_info(
    hello_ack: &totalcontrol_link::payload::HelloAck,
    model: &str,
    profile: Option<ProfileId>,
) -> crate::device_service::DeviceInfo {
    let info = {
        let mock = mock_handle_for(model, profile);
        let mut info = crate::device_service::capture_info(&mock);
        // The topology comes from the mock profile, but the served
        // unit is real hardware behind TCS. Reporting mock here makes
        // the Tick fallback replace this mirror with a direct device,
        // and labels the window simulated. Identity comes from the
        // HelloAck instead.
        info.is_mock = false;
        // The mock capture's card id is a topology name (`FirefaceUC`),
        // never a real ALSA card id (`Fireface`). It must not stand in
        // for the served unit's card: the served id arrives on the midi
        // settings plane (`served_card_id`), and until it does the unit
        // matches no local card by name.
        info.card_id = String::new();
        // TCS meters ride the link meter frames, playback included.
        info.device_playback_meters = true;
        if let Some(id) = profile {
            // The profile row is the identity source: canonical
            // model and kind come from it unconditionally, so a
            // transported personality is classified by its exact
            // profile, never by a shared model name.
            let row = totalcontrol_core::profiles::profile(id);
            info.model_name = if hello_ack.device.model.is_empty() {
                row.model_name.to_string()
            } else {
                hello_ack.device.model.clone()
            };
            info.canonical_model = row.model_name.to_string();
            if let Some(kind) = crate::app::DeviceKind::from_profile_id(id) {
                info.kind = kind;
            }
        } else if !hello_ack.device.model.is_empty() {
            info.model_name = hello_ack.device.model.clone();
            // Identity is the served unit, not the mock topology source:
            // keep the canonical name in step so workspace compatibility
            // and kind selection see the real model.
            let canonical = hello_ack
                .device
                .model
                .strip_suffix(" (mock)")
                .unwrap_or(&hello_ack.device.model);
            if let Some(kind) = crate::app::DeviceKind::from_canonical_model(canonical) {
                info.canonical_model = canonical.to_string();
                info.kind = kind;
            }
        }
        let serial = (!hello_ack.device.serial.is_empty())
            .then(|| hello_ack.device.serial.clone());
        info.serial = serial.clone();
        // The served firmware rides the handshake identity like the
        // serial; the mock topology source has none.
        info.firmware = hello_ack.device.firmware;
        info.hardware_revision = hello_ack.device.hardware_revision;
        // The Fireface 802 FS law is per unit: a served 802 whose
        // hardware revision is at least 200 carries the dual-optical
        // rows and the termination position.
        if profile == Some(ProfileId::Fireface802)
            && hello_ack
                .device
                .hardware_revision
                .is_some_and(|rev| rev >= 200)
        {
            info.capabilities.optical_out_fs = true;
            info.capabilities.word_clock_termination = true;
        }
        info.target = crate::app::DeviceTarget {
            kind: info.kind,
            serial,
            incompatible: false,
        };
        info
    };
    info
}

/// Adopt one handshake's units list, served identity, and mirror
/// identity into the shared state.
fn adopt_hello(
    shared: &Arc<Mutex<Shared>>,
    ack: &totalcontrol_link::payload::HelloAck,
    model: &str,
    profile: Option<ProfileId>,
) {
    let mut shared = shared.lock().unwrap();
    shared.info = Some(served_info(ack, model, profile));
    if !ack.endpoint.is_empty() {
        shared.endpoint = Some(ack.endpoint.clone());
    }
    shared.units = ack.present_units.clone();
    shared.served = if ack.device.model.is_empty() {
        None
    } else {
        Some(ack.device.clone())
    };
    // Derived live from served presence, as in `publish`.
    shared.connected = shared.served.is_some();
    shared.generation += 1;
    update_notify().notify_one();
}

/// Start the TC client against TCS at `target` (a Unix socket path
/// or a `tcp://host:port` address). The window opens immediately:
/// the bootstrap thread retries the handshake until TCS answers,
/// then the session thread owns the connection. Until then the
/// mirror shows the placeholder profile, disconnected.
pub fn client(target: &str) -> TcClientInit {
    let meters = Arc::new(Mutex::new(crate::device_service::MeterSnapshot::default()));
    let scene = totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
    let shared = Arc::new(Mutex::new(Shared {
        scene: scene.clone(),
        generation: 0,
        seen: 0,
        connected: false,
        notice: None,
        pending_export: None,
        settings: std::collections::HashMap::new(),
        engine: None,
        logs: Vec::new(),
        dialog: None,
        snapshot_names: Default::default(),
        eq_preset_names: std::array::from_fn(|i| format!("EQ Preset {}", i + 1)),
        dyn_preset_names: std::array::from_fn(|i| format!("Dynamics Preset {}", i + 1)),
        units: vec![totalcontrol_link::payload::DeviceIdentity {
            model: "Fireface UCX".to_string(),
            serial: String::new(),
            mock: true,
            incompatible: false,
            profile_id: Some(ProfileId::UcxIf0.label().to_string()),
            firmware: None,
            hardware_revision: None,
        }],
        served: None,
        info: None,
        endpoint: None,
        current_submix: None,
        groups_fader: Default::default(),
        groups_mute: Default::default(),
        groups_solo: Default::default(),
        free_group: (Vec::new(), false),
        group_masks: Default::default(),
        global_masters: (true, true),
        hidden_channels: Vec::new(),
        layout_occupied: [false; 6],
        channel_trims: Vec::new(),
        snapshot_dirty: false,
        layout_current: 0,
        preset_selected: Vec::new(),
        channel_visibility: None,
        surface_windows: Vec::new(),
        snapshot_current: None,
        layout_names: std::array::from_fn(|i| format!("Layout {}", i + 1)),
    }));
    let (commands, inbox) = crate::device_service::CommandSender::pair();
    let info = {
        let mock = mock_handle("Fireface UCX");
        crate::device_service::capture_info(&mock)
    };
    let device = DeviceHandle::Mirror(Mirror::new(
        Snapshot {
            scene,
            info,
            connected: false,
            hardware_volume: None,
            panel_selection: None,
            at: Instant::now(),
            errors: vec![READ_ONLY_NOTICE.to_string()],
        },
        commands,
        Arc::clone(&meters),
    ));
    let (action_tx, action_rx) = std::sync::mpsc::channel::<Outbound>();
    let handle = TcClientHandle { shared: Arc::clone(&shared), action_tx };
    let owned_path = target.to_string();
    std::thread::spawn(move || {
        let mut action_rx = Some(action_rx);
        loop {
            match connect_raw(&owned_path) {
                Ok((session, ack, records, model, profile)) => {
                    adopt_hello(&shared, &ack, &model, profile);
                    publish(&shared, &model, profile, &records);
                    let rx = action_rx.take().expect("session action channel");
                    session_loop(
                        owned_path.clone(),
                        session,
                        records,
                        model,
                        profile,
                        Arc::clone(&shared),
                        Arc::clone(&meters),
                        Arc::clone(&inbox),
                        rx,
                    );
                    // The session thread only returns when its event
                    // channel dies. Stay disconnected from here.
                    mark_disconnected(&shared);
                    return;
                }
                Err(_) => {
                    mark_disconnected(&shared);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
    });
    TcClientInit { device, handle }
}

fn is_link_record(key: &totalcontrol_link::record::Key) -> bool {
    // Channel link records: property 0x0000, blocks 0..=2.
    // Cell level records share property byte 0 but carry a
    // destination byte from 2 up.
    if key[0] != 0 || key[1] != 0 {
        return false;
    }
    let element = u16::from_le_bytes([key[2], key[3]]);
    matches!((element >> 12) & 0x7, 0 | 1 | 2)
}

fn publish(shared: &Arc<Mutex<Shared>>, model: &str, profile: Option<ProfileId>, records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>) {
    let started = Instant::now();
    let list: Vec<Record> = records.iter().map(|(k, v)| (*k, *v)).collect();
    let scene = totalcontrol_link::project::records_to_scene_for(profile, model, &list);
    let names = snapshot_names(records);
    if trace() {
        let slots: Vec<String> = scene
            .inputs
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, c)| format!("in{i}={:?}", c.volumes))
            .collect();
        let an = scene.outputs.get(2).map(|o| o.volume);
        let ph = scene.outputs.get(0).map(|o| o.volume);
        let ph2 = scene.outputs.get(1).map(|o| o.volume);
        eprintln!(
            "link PROJECT ts_ms={} {} outAN={an:?} outPH={ph:?}/{ph2:?} publish_us={}",
            unix_ms(),
            slots.join(" "),
            started.elapsed().as_micros()
        );
    }
    let submix_key = totalcontrol_link::payload::block5_record(0x0032, [0u8; 4]).0;
    let current_submix = records
        .get(&submix_key)
        .map(|v| totalcontrol_link::record::value_f32(v).round().clamp(0.0, 255.0) as u8);
    // Served group masks/flags, hide state and layout occupancy, parsed
    // from the cumulative record set for adoption by the GUI.
    let order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, model);
    let mut groups_fader: ([Vec<ChannelId>; 4], [bool; 4]) = Default::default();
    let mut groups_mute: ([Vec<ChannelId>; 4], [bool; 4]) = Default::default();
    let mut groups_solo: ([Vec<ChannelId>; 4], [bool; 4]) = Default::default();
    let mut free_group: (Vec<ChannelId>, bool) = (Vec::new(), false);
    let mut group_masks = ServedGroupMasks::default();
    let mut global_masters = (true, true);
    let mut hidden_channels: Vec<ChannelId> = Vec::new();
    // Slot occupancy rides the engine-status plane (server slot
    // presence): a stored layout that hides no channel sets no
    // 0x0033 mask bit, so the records alone cannot carry it.
    let mut snapshot_current: Option<u8> = None;
    fn push_member(
        groups: &mut [Vec<ChannelId>; 4],
        slot: usize,
        cid: ChannelId,
        mask: u32,
        bit: u32,
    ) {
        if mask & bit != 0 && !groups[slot].contains(&cid) {
            groups[slot].push(cid);
        }
    }
    for (key, value) in records {
        let v = totalcontrol_link::record::value_f32(value);
        let element = u16::from_le_bytes([key[2], key[3]]);
        let block = (element >> 12) & 0x7;
        if block == 3 {
            let prop = u16::from_le_bytes([key[0], key[1]]);
            match prop {
                0x0000 => {
                    let slot = v.round() as i64;
                    snapshot_current = (1..=8).contains(&slot).then_some(slot as u8);
                }
                0x0001 => global_masters.0 = v != 0.0,
                0x0002 => global_masters.1 = v != 0.0,
                0x0003..=0x0006 => {
                    groups_mute.1[(prop - 0x0003) as usize] = v != 0.0;
                }
                0x0007..=0x000a => {
                    groups_solo.1[(prop - 0x0007) as usize] = v != 0.0;
                }
                0x000b..=0x000e => {
                    groups_fader.1[(prop - 0x000b) as usize] = v != 0.0;
                }
                0x000f => free_group.1 = v != 0.0,
                _ => {}
            }
            continue;
        }
        if block == 4 && element & 0x0200 != 0 {
            let prop = u16::from_le_bytes([key[0], key[1]]);
            if prop == 2 {
                let mask = v as i32 as u32;
                if mask != 0 {
                    let disp = (element & 0xff) as usize;
                    let cid = ChannelId::Output(order.internal_channel(disp));
                    group_masks.outputs.insert(cid, mask);
                    for slot in 0..4 {
                        push_member(&mut groups_mute.0, slot, cid, mask, 0x2 << slot);
                        push_member(&mut groups_solo.0, slot, cid, mask, 0x80 << slot);
                        push_member(&mut groups_fader.0, slot, cid, mask, 0x1000 << slot);
                    }
                    if mask & 0x10000 != 0 && !free_group.0.contains(&cid) {
                        free_group.0.push(cid);
                    }
                }
            }
            continue;
        }
        if key[0] == 2 && key[3] & 0x40 != 0 {
            let mask = v as i32 as u32;
            if mask != 0 {
                let src = key[2] as usize + if key[3] & 1 == 1 { 18 } else { 0 };
                let cid = if src >= 18 {
                    ChannelId::Playback(src - 18)
                } else {
                    ChannelId::Input(src)
                };
                group_masks.cells.insert((cid, key[1]), mask);
                for slot in 0..4 {
                    push_member(&mut groups_mute.0, slot, cid, mask, 0x2 << slot);
                    push_member(&mut groups_solo.0, slot, cid, mask, 0x80 << slot);
                    push_member(&mut groups_fader.0, slot, cid, mask, 0x1000 << slot);
                }
                if mask & 0x10000 != 0 && !free_group.0.contains(&cid) {
                    free_group.0.push(cid);
                }
            }
            continue;
        }
        if block <= 2 {
            let prop = u16::from_le_bytes([key[0], key[1]]);
            let ch = ((element >> 4) & 0xff) as usize;
            let cid = match block {
                0 => ChannelId::Input(ch),
                1 => ChannelId::Playback(ch),
                _ => ChannelId::Output(order.internal_channel(ch)),
            };
            match prop {
                0x0030 => {
                    if v > 0.5 && !hidden_channels.contains(&cid) {
                        hidden_channels.push(cid);
                    }
                }
                _ => {}
            }
        }
    }
    let mut shared = shared.lock().unwrap();
    shared.scene = scene;
    shared.current_submix = current_submix;
    shared.groups_fader = groups_fader;
    shared.groups_mute = groups_mute;
    shared.groups_solo = groups_solo;
    shared.free_group = free_group;
    shared.group_masks = group_masks;
    shared.global_masters = global_masters;
    shared.hidden_channels = hidden_channels;
    shared.snapshot_current = snapshot_current;
    shared.layout_names = layout_names(records);
    shared.snapshot_names = names;
    shared.eq_preset_names = eq_preset_names(records);
    shared.dyn_preset_names = dyn_preset_names(records);
    shared.generation += 1;
    update_notify().notify_one();
    // Connected means a unit is served, not merely that the link is
    // up: TCS answers happily with no device present (unit powered
    // off), and the GUI must say disconnected then. This is derived
    // live on every publication; it is never a saved setting.
    shared.connected = shared.served.is_some();
    drop(shared);
    // Wake the GUI at once: a TM-originated drag must not wait for
    // the next idle tick to reach the faders.
    update_notify().notify_one();
}

/// One block-5 slot name from its eight served chunks at `base`.
fn slot_name(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    base: u16,
    slot: usize,
) -> String {
    let mut buf = [0u8; 32];
    for chunk in 0..8 {
        let property = base + slot as u16 + (chunk as u16) * 0x100;
        if let Some(value) = records.get(&totalcontrol_link::payload::block5_record(property, [0u8; 4]).0) {
            buf[chunk * 4..chunk * 4 + 4].copy_from_slice(value);
        }
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(32);
    String::from_utf8_lossy(&buf[..end]).trim_end().to_string()
}

/// The eight snapshot slot names from the served block-5 name buffers.
fn snapshot_names(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) -> [String; 8] {
    std::array::from_fn(|slot| slot_name(records, 0x0014, slot))
}

/// The EQ preset label a slot shows while the server serves no
/// name for it: the default table label (`EQ Preset N`).
pub(crate) fn default_eq_preset_name(slot: usize) -> String {
    format!("EQ Preset {}", slot + 1)
}

/// The sixteen EQ preset names from the served block-5 buffers
/// (base `0x0080`); an empty served name reads as the slot's
/// default label.
fn eq_preset_names(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) -> [String; 16] {
    std::array::from_fn(|slot| {
        let name = slot_name(records, 0x0080, slot);
        if name.is_empty() {
            default_eq_preset_name(slot)
        } else {
            name
        }
    })
}

/// The Dynamics preset label a slot shows while the server serves
/// no name for it: the default table label (`Dynamics Preset N`).
pub(crate) fn default_dyn_preset_name(slot: usize) -> String {
    format!("Dynamics Preset {}", slot + 1)
}

/// The sixteen Dynamics preset names from the served block-5
/// buffers (base `0x0090`); an empty served name reads as the
/// slot's default label.
fn dyn_preset_names(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) -> [String; 16] {
    std::array::from_fn(|slot| {
        let name = slot_name(records, 0x0090, slot);
        if name.is_empty() {
            default_dyn_preset_name(slot)
        } else {
            name
        }
    })
}

/// The six layout slot names from the served block-5 name buffers.
fn layout_names(
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) -> [String; 6] {
    std::array::from_fn(|slot| slot_name(records, 0x2014, slot))
}

fn rename_slot_name_records(
    session: &Session,
    records: &BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    base: u16,
    slot: usize,
    name: &str,
    writes: &mut WriteState,
) {
    // Current 32-byte buffer from served records; replace prefix+terminator.
    let mut buf = [0u8; 32];
    for chunk in 0..8 {
        let property = base + slot as u16 + (chunk as u16) * 0x100;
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
        let property = base + slot as u16 + (chunk as u16) * 0x100;
        let mut value = [0u8; 4];
        value.copy_from_slice(&buf[chunk * 4..chunk * 4 + 4]);
        chunk_records.push(totalcontrol_link::payload::block5_record(property, value));
    }
    writes.next_request += 1;
    let _ = session.send_set_batch(&chunk_records, writes.next_request, 0, false);
}

/// Wake edges for the GUI subscriptions: a published scene wakes
/// the Tick handler at once, and the first active meter frame
/// after silence wakes the meter canvases.
static UPDATE_NOTIFY: std::sync::OnceLock<Arc<tokio::sync::Notify>> = std::sync::OnceLock::new();
static METER_NOTIFY: std::sync::OnceLock<Arc<tokio::sync::Notify>> = std::sync::OnceLock::new();

fn update_notify() -> Arc<tokio::sync::Notify> {
    Arc::clone(UPDATE_NOTIFY.get_or_init(|| Arc::new(tokio::sync::Notify::new())))
}

fn meter_notify() -> Arc<tokio::sync::Notify> {
    Arc::clone(METER_NOTIFY.get_or_init(|| Arc::new(tokio::sync::Notify::new())))
}

/// Yields whenever the session thread publishes a new scene.
pub fn update_stream() -> impl iced::futures::Stream<Item = ()> {
    iced::futures::stream::unfold(update_notify(), |notify| async move {
        notify.notified().await;
        Some(((), notify))
    })
}

/// Yields when meter activity starts after silence.
pub fn meter_stream() -> impl iced::futures::Stream<Item = ()> {
    iced::futures::stream::unfold(meter_notify(), |notify| async move {
        notify.notified().await;
        Some(((), notify))
    })
}

/// Linear amplitude for a frame level in dB.  The meter bus carries
/// linear amplitudes (the device service writes the same scale);
/// storing dB here drew every meter at the floor.
fn db_to_linear(db: f32) -> f32 {
    if !db.is_finite() || db <= -200.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

fn write_meters(
    bus: &Arc<Mutex<crate::device_service::MeterSnapshot>>,
    frame: &totalcontrol_link::payload::MeterFrame,
    order: &totalcontrol_link::addressing::DisplayOrder,
    ballistics_base: crate::widgets::fader::MeterBallistics,
) {
    use totalcontrol_link::payload::meter_over;
    let mut snap = bus.lock().unwrap();
    let peak = |i: usize| frame.channels.get(i).map(|c| db_to_linear(c.peak_db)).unwrap_or(0.0);
    let rms = |i: usize| frame.channels.get(i).map(|c| db_to_linear(c.rms_db)).unwrap_or(0.0);
    // The generic over law, unconditional on the model: the frame's
    // own over OR the shared peak threshold.  Publishing the frame
    // flag alone suppressed every OVR whose producer carried no over
    // word, because the fader's peak fallback only fires on `None`.
    let over = |i: usize| {
        frame
            .channels
            .get(i)
            .map(|c| meter_over(c.peak_db, c.over))
            .unwrap_or(false)
    };
    let was_active = snap.active;
    let mut fresh_peaks = [[0.0f32; 18]; 3];
    for i in 0..18 {
        snap.inputs[i] = rms(i);
        fresh_peaks[0][i] = peak(i);
        snap.playbacks[i] = rms(18 + i);
        fresh_peaks[1][i] = peak(18 + i);
        // Frame outputs are in display (TotalMix row) order; the
        // bus slots are internal channels, like the device
        // service writes.  Without the remap the AN 1/2 strip
        // showed the AN 3/4 signal on the UCX.
        let internal = order.internal_channel(i);
        if internal < 18 {
            snap.outputs[internal] = rms(36 + i);
            fresh_peaks[2][internal] = peak(36 + i);
        }
    }
    // Post-effects tap channels, same layout as `channels`, when the
    // server's backend carries one.  Published alongside the standard
    // arrays; the tick selects between them under the one `post fx`
    // switch, so both producers fill both sets.
    let post_peak = |i: usize| {
        frame
            .post_channels
            .get(i)
            .map(|c| db_to_linear(c.peak_db))
            .unwrap_or(0.0)
    };
    let post_rms = |i: usize| {
        frame
            .post_channels
            .get(i)
            .map(|c| db_to_linear(c.rms_db))
            .unwrap_or(0.0)
    };
    snap.post_fx_available = !frame.post_channels.is_empty();
    let mut fresh_post_peaks = [[0.0f32; 18]; 2];
    for i in 0..18 {
        snap.inputs_post[i] = post_rms(i);
        fresh_post_peaks[0][i] = post_peak(i);
        let internal = order.internal_channel(i);
        if internal < 18 {
            snap.outputs_post[internal] = post_rms(36 + i);
            fresh_post_peaks[1][internal] = post_peak(36 + i);
        }
    }
    snap.input_peaks_post = fresh_post_peaks[0];
    snap.output_peaks_post = fresh_post_peaks[1];
    if let Some(fx) = frame.channels.get(54) {
        snap.fx[0] = db_to_linear(fx.rms_db);
        snap.fx_overload[0] = over(54);
    }
    if let Some(fx) = frame.channels.get(55) {
        snap.fx[1] = db_to_linear(fx.rms_db);
        snap.fx_overload[1] = over(55);
    }
    // One ballistics law for both producers: the served model's
    // measured rates with the user's VU-release choice applied. The
    // snapshot carries the raw peak word; the canvas holds and falls
    // it (`advance_bus`), the one place the peak line's law lives.
    let ballistics = crate::device_service::effective_ballistics(
        ballistics_base,
        snap.vu_release_db_s,
        snap.peak_hold_s,
        snap.rms_plus_3db,
    );
    snap.ballistics = ballistics;
    let now = Instant::now();
    snap.input_peaks = fresh_peaks[0];
    snap.playback_peaks = fresh_peaks[1];
    snap.output_peaks = fresh_peaks[2];
    snap.input_ovr = Some(std::array::from_fn(|i| over(i)));
    snap.playback_ovr = Some(std::array::from_fn(|i| over(18 + i)));
    snap.output_ovr = Some(std::array::from_fn(|internal| over(36 + order.display_channel(internal))));
    snap.connected = true;
    // -60 dB in linear amplitude is 0.001.  The FX slots ride at
    // channels 54 and 55 and carry silence when TCS has no FX
    // readings, so they never hold the bus active on their own.
    // Held peaks keep the bus live while they fall, as in the
    // device service's activity rule.
    snap.active = snap.inputs.iter().chain(&snap.playbacks).chain(&snap.outputs).any(|v| *v > 0.001)
        || snap.input_peaks.iter().chain(&snap.playback_peaks).chain(&snap.output_peaks).any(|v| *v > 0.0005);
    snap.at = Some(now);
    let now_active = snap.active;
    drop(snap);
    if now_active && !was_active {
        meter_notify().notify_one();
    }
    if trace() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static METERS: AtomicU64 = AtomicU64::new(0);
        let n = METERS.fetch_add(1, Ordering::Relaxed);
        if n % 60 == 0 {
            let loudest = frame
                .channels
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.rms_db.partial_cmp(&b.1.rms_db).unwrap())
                .map(|(i, c)| (i, c.rms_db));
            eprintln!(
                "link METERS seq={} active={} loudest={loudest:?}",
                frame.seq, now_active
            );
        }
    }
}

fn session_loop(
    path: String,
    mut session: Session,
    mut records: BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    mut model: String,
    mut profile: Option<ProfileId>,
    shared: Arc<Mutex<Shared>>,
    meters: Arc<Mutex<crate::device_service::MeterSnapshot>>,
    inbox: Arc<crate::device_service::CommandInbox>,
    action_rx: std::sync::mpsc::Receiver<Outbound>,
) {
    if trace() {
        eprintln!("link SESSION inbox={:p}", Arc::as_ptr(&inbox));
    }
    let mut writes = WriteState::default();
    let mut last_ping = Instant::now();
    let mut last_rx = Instant::now();
    let mut meter_order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, &model);
    let mut meter_ballistics = ballistics_for_profile(profile, &model);
    let mut publish_dirty = false;
    let mut last_publish = Instant::now() - Duration::from_millis(16);
    loop {
        if last_ping.elapsed() >= Duration::from_secs(1) {
            let _ = session.ping();
            last_ping = Instant::now();
        }
        if last_rx.elapsed() > Duration::from_secs(3) {
            // No server frame of any kind for 3 s: the connection is
            // dead or half-open. Reconnect; the snapshot re-syncs.
            session.shutdown();
            session = reconnect(&path, &shared);
            let (new_model, new_profile) = ack_model_profile(&session.hello_ack);
            model = new_model;
            profile = new_profile;
            meter_order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, &model);
            meter_ballistics = ballistics_for_profile(profile, &model);
            adopt_hello(&shared, &session.hello_ack.clone(), &model, profile);
            last_rx = Instant::now();
            last_ping = Instant::now();
        }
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
                    if slot < 8 {
                        rename_slot_name_records(&session, &records, 0x0014, slot, &name, &mut writes);
                    }
                }
                Outbound::RenameEqPreset { slot, name } => {
                    if slot < 16 {
                        rename_slot_name_records(&session, &records, 0x0080, slot, &name, &mut writes);
                    }
                }
                Outbound::RenameDynPreset { slot, name } => {
                    if slot < 16 {
                        rename_slot_name_records(&session, &records, 0x0090, slot, &name, &mut writes);
                    }
                }
                Outbound::RenameLayout { slot, name } => {
                    if slot < 6 {
                        rename_slot_name_records(&session, &records, 0x2014, slot, &name, &mut writes);
                    }
                }
            }
        }
        drain_writes(&inbox, &session, &shared, &mut writes, &model, profile, &mut records);
        let ev = session.events.recv_timeout(Duration::from_millis(5));
        if ev.is_ok() {
            last_rx = Instant::now();
        }
        let timed_out = matches!(ev, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
        match ev {
            Ok(ClientEvent::Snapshot { records: snap, .. }) => {
                records = snap.into_iter().collect();
                writes.pending.clear();
                publish_dirty = true;
            }
            Ok(ClientEvent::Delta { records: delta, .. }) => {
                let confirmed: Vec<_> = delta.iter().map(|(k, _)| *k).collect();
                for (k, v) in delta {
                    records.insert(k, v);
                }
                // Echoed keys are confirmed. Drop them from pending.
                for (_, entries) in writes.pending.iter_mut() {
                    entries.retain(|(k, _, _)| !confirmed.contains(k));
                }
                writes.pending.retain(|(_, entries)| !entries.is_empty());
                publish_dirty = true;
                // Link transitions fold or unfold cell records.
                // Folded records disappear from the served blob.
                // A cumulative map keeps them stale, so replace the
                // map with a fresh snapshot after any link delta.
                if confirmed.iter().any(|k| is_link_record(k)) {
                    let _ = session.request_resync();
                }
            }
            Ok(ClientEvent::Ack(ack)) => {
                handle_ack(&mut records, &shared, &model, profile, &mut writes, &ack);
            }
            Ok(ClientEvent::Meters(frame)) => {
                write_meters(&meters, &frame, &meter_order, meter_ballistics)
            }
            Ok(ClientEvent::SettingsResult(result)) => {
                if result.ok {
                    if let Some(data) = result.data {
                        let mut shared = shared.lock().unwrap();
                        shared
                            .settings
                            .insert(result.page.clone(), (result.revision, data));
                        shared.generation += 1;
                        update_notify().notify_one();
                    }
                }
            }
            Ok(ClientEvent::Event(event)) if event.kind == "units_changed" => {
                let present: Vec<totalcontrol_link::payload::DeviceIdentity> =
                    serde_json::from_value(
                        event.detail.get("present").cloned().unwrap_or_default(),
                    )
                    .unwrap_or_default();
                let served: Option<totalcontrol_link::payload::DeviceIdentity> =
                    serde_json::from_value(
                        event.detail.get("served").cloned().unwrap_or_default(),
                    )
                    .ok()
                    .flatten();
                let mut shared = shared.lock().unwrap();
                if !present.is_empty() {
                    shared.units = present;
                }
                shared.served = served;
                // Derived live from served presence, as in `publish`.
                shared.connected = shared.served.is_some();
                shared.generation += 1;
                update_notify().notify_one();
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
                update_notify().notify_one();
            }
            Ok(ClientEvent::DialogClosed(closed)) => {
                let mut shared = shared.lock().unwrap();
                if shared.dialog.as_ref().is_some_and(|(id, _, _)| *id == closed.id) {
                    shared.dialog = None;
                }
                shared.generation += 1;
                update_notify().notify_one();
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
                // Layout slot occupancy is server slot presence,
                // carried on the status plane because a stored layout
                // that hides nothing sets no served mask bit.
                let occupied = status
                    .get("layout_occupied")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        std::array::from_fn(|i| {
                            arr.get(i).and_then(|v| v.as_bool()).unwrap_or(false)
                        })
                    });
                // Host-only trims ride the status plane: they have
                // no served record. Entries are [block, internal
                // channel index, dB]; absence means trim 0. The
                // snapshot load preferences are GUI-local and never
                // ride this plane.
                fn status_channel(block: u64, index: usize) -> Option<ChannelId> {
                    match block {
                        0 => Some(ChannelId::Input(index)),
                        1 => Some(ChannelId::Playback(index)),
                        2 => Some(ChannelId::Output(index)),
                        _ => None,
                    }
                }
                let trims = status.get("channel_trims").and_then(|v| v.as_array()).map(|arr| {
                    arr.iter()
                        .filter_map(|entry| {
                            let entry = entry.as_array()?;
                            let cid = status_channel(
                                entry.first()?.as_u64()?,
                                entry.get(1)?.as_u64()? as usize,
                            )?;
                            Some((cid, entry.get(2)?.as_f64()? as f32))
                        })
                        .collect::<Vec<_>>()
                });
                let snapshot_dirty = status.get("snapshot_dirty").and_then(|v| v.as_bool());
                let layout_current = status
                    .get("layout_current")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u8);
                // Remembered preset picks: [family, sub, block,
                // channel, zero-based slot]; sub 1 is the Factory
                // list, sub 0 Recall. The server list replaces ours.
                let preset_selected = status
                    .get("preset_selected")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|entry| {
                                let entry = entry.as_array()?;
                                let cid = status_channel(
                                    entry.get(2)?.as_u64()?,
                                    entry.get(3)?.as_u64()? as usize,
                                )?;
                                Some((
                                    cid,
                                    entry.first()?.as_u64()? == 0,
                                    entry.get(1)?.as_u64()? == 1,
                                    entry.get(4)?.as_u64()? as usize,
                                ))
                            })
                            .collect::<Vec<_>>()
                    });
                // Visibility masks: [block, channel, mask] entries.
                // The key is absent until a GUI first publishes a
                // document; once present (even as an empty list) the
                // server document replaces the local one.
                let channel_visibility = status
                    .get("channel_visibility")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|entry| {
                                let entry = entry.as_array()?;
                                let cid = status_channel(
                                    entry.first()?.as_u64()?,
                                    entry.get(1)?.as_u64()? as usize,
                                )?;
                                Some((cid, entry.get(2)?.as_u64()? as u16))
                            })
                            .collect::<Vec<_>>()
                    });
                // TCS-run surface windows: [key, [[block, channel],
                // ...]] entries. The key is always present from a
                // TCS that serves it; flatten to the channel union.
                let surface_windows = status
                    .get("surface_windows")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .flat_map(|entry| {
                                entry
                                    .as_array()
                                    .and_then(|entry| entry.get(1))
                                    .and_then(|v| v.as_array())
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|cell| {
                                        let cell = cell.as_array()?;
                                        status_channel(
                                            cell.first()?.as_u64()?,
                                            cell.get(1)?.as_u64()? as usize,
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .collect::<Vec<_>>()
                    });
                let mut shared = shared.lock().unwrap();
                if let Some(entries) = channel_visibility {
                    shared.channel_visibility = Some(entries);
                }
                if let Some(windows) = surface_windows {
                    shared.surface_windows = windows;
                }
                if let Some(dirty) = snapshot_dirty {
                    shared.snapshot_dirty = dirty;
                }
                if let Some(current) = layout_current {
                    shared.layout_current = current;
                }
                if let Some(occupied) = occupied {
                    shared.layout_occupied = occupied;
                }
                if let Some(trims) = trims {
                    shared.channel_trims = trims;
                }
                if let Some(selected) = preset_selected {
                    shared.preset_selected = selected;
                }
                shared.engine = Some(status);
                shared.generation += 1;
                update_notify().notify_one();
            }
            Ok(ClientEvent::Log { source, line }) => {
                let mut shared = shared.lock().unwrap();
                if shared.logs.len() >= 500 {
                    shared.logs.remove(0);
                }
                shared.logs.push((source, line));
                shared.generation += 1;
                update_notify().notify_one();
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
                session = reconnect(&path, &shared);
                let (new_model, new_profile) = ack_model_profile(&session.hello_ack);
                model = new_model;
                profile = new_profile;
                meter_order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, &model);
                meter_ballistics = ballistics_for_profile(profile, &model);
                adopt_hello(&shared, &session.hello_ack.clone(), &model, profile);
                last_rx = Instant::now();
                last_ping = Instant::now();
            }
            Ok(ClientEvent::Closed(_)) => {
                session.shutdown();
                session = reconnect(&path, &shared);
                let (new_model, new_profile) = ack_model_profile(&session.hello_ack);
                model = new_model;
                profile = new_profile;
                meter_order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, &model);
                meter_ballistics = ballistics_for_profile(profile, &model);
                adopt_hello(&shared, &session.hello_ack.clone(), &model, profile);
                last_rx = Instant::now();
                last_ping = Instant::now();
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                mark_disconnected(&shared);
                return;
            }
        }
        // Publish coalescing: a TM drag delivers deltas faster
        // than a full projection runs.  Fold every delta that
        // arrives within one projection window, then publish the
        // newest map once.  A timeout flushes the tail so the
        // final value of a drag lands within one recv window.
        if publish_dirty
            && (timed_out || last_publish.elapsed() >= Duration::from_millis(4))
        {
            publish(&shared, &model, profile, &records);
            publish_dirty = false;
            last_publish = Instant::now();
        }
    }
}

fn mark_disconnected(shared: &Arc<Mutex<Shared>>) {
    let mut s = shared.lock().unwrap();
    s.connected = false;
    s.generation += 1;
    update_notify().notify_one();
}

/// Reconnect until the server answers.
///
/// A client must keep maintaining state: giving up would leave the window
/// frozen with writes queued forever, which looks like lost updates.  The
/// shared state is marked disconnected while waiting so the window says so,
/// and the first update after the handshake clears the flag.
fn reconnect(target: &str, shared: &Arc<Mutex<Shared>>) -> Session {
    let mut announced = false;
    loop {
        let hello = hello();
        if let Ok(s) = connect_session(target, hello) {
            return s;
        }
        if !announced {
            mark_disconnected(shared);
            announced = true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The control a continuous write targets. Writes to the same key inside
/// the coalesce window share one gesture id, so the server journals the
/// whole drag as a single undo entry. `Fader` is a cell/volume write keyed
/// by (source block, source, destination); `Channel` is a channel-record
/// edit (EQ band, dynamics, gain, width, …) keyed by (block, channel).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GestureKey {
    Fader(u8, usize, usize),
    Channel(u8, usize),
}

/// Derive the gesture key of a record batch from its first record, so a
/// continuous `Run` edit coalesces like a fader drag. A cell record keys
/// on its (source block, source, destination); a channel record keys on
/// its (block, channel), which keeps every tick of an EQ-band or dynamics
/// drag on one gesture. Returns `None` for an empty batch.
fn gesture_key_for_records(records: &[totalcontrol_link::record::Record]) -> Option<GestureKey> {
    let (key, _) = records.first()?;
    let element = u16::from_le_bytes([key[2], key[3]]);
    let block = ((element >> 12) & 0x7) as u8;
    if key[3] & 0x40 != 0 {
        // Cell record: kind nibble carries the source block, key[2] the
        // source, key[1] the destination.
        Some(GestureKey::Fader(key[3] & 0x0f, key[2] as usize, key[1] as usize))
    } else {
        let channel = ((element >> 4) & 0xff) as usize;
        Some(GestureKey::Channel(block, channel))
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
    last_key: Option<GestureKey>,
    noticed_drop: bool,
    /// Provisional writes awaiting their Ack:
    /// request id -> (key, provisional value, confirmed value before it).
    pending: Vec<(u64, Vec<(totalcontrol_link::record::Key, totalcontrol_link::record::Value, Option<totalcontrol_link::record::Value>)>)>,
}

fn volume_record(
    channel: totalcontrol_core::ChannelId,
    output: usize,
    value: f32,
    order: &totalcontrol_link::addressing::DisplayOrder,
) -> totalcontrol_link::record::Record {
    use totalcontrol_core::ChannelId;
    let db = if value <= 0.0 {
        -300.0
    } else {
        (20.0 * value.log10()).clamp(-65.0, 6.0)
    };
    match channel {
        // `output` is the internal submix pair; the wire carries the
        // display pair. The Main pseudo-pair writes destination 0.
        ChannelId::Input(i) => {
            if output == totalcontrol_link::addressing::MAIN_PAIR {
                totalcontrol_link::payload::main_level_record(i as u8, false, db)
            } else {
                totalcontrol_link::payload::cell_level_record(
                    order.dest_block(output, 0) as u8,
                    i as u8,
                    false,
                    db,
                )
            }
        }
        ChannelId::Playback(i) => {
            if output == totalcontrol_link::addressing::MAIN_PAIR {
                totalcontrol_link::payload::main_level_record(i as u8, true, db)
            } else {
                totalcontrol_link::payload::cell_level_record(
                    order.dest_block(output, 0) as u8,
                    i as u8,
                    true,
                    db,
                )
            }
        }
        ChannelId::Output(i) => totalcontrol_link::payload::fader_record(
            order.display_channel(i) as u8,
            0,
            db,
        ),
    }
}

fn mute_record(
    channel: totalcontrol_core::ChannelId,
    mute: bool,
    order: &totalcontrol_link::addressing::DisplayOrder,
) -> totalcontrol_link::record::Record {
    use totalcontrol_core::ChannelId;
    let (block, index) = match channel {
        ChannelId::Input(i) => (0u8, i),
        ChannelId::Playback(i) => (1u8, i),
        ChannelId::Output(i) => (2u8, order.display_channel(i)),
    };
    totalcontrol_link::payload::channel_record(block, index as u8, 0x0002, if mute { 1.0 } else { 0.0 })
}

/// Unix time in milliseconds, for correlating the env-gated trace hooks
/// across processes when measuring end-to-end lag.
fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("TOTALCONTROL_LOG_WRITES").is_some())
}

fn trace_records(label: &str, records: &[(totalcontrol_link::record::Key, totalcontrol_link::record::Value)]) {
    if !trace() {
        return;
    }
    let list: Vec<String> = records
        .iter()
        .map(|(k, v)| format!("{:02x?}={:.2}", k, totalcontrol_link::record::value_f32(v)))
        .collect();
    eprintln!("link {label} n={} [{}]", records.len(), list.join(" "));
}

fn records_map_insert(
    records: &mut BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    key: totalcontrol_link::record::Key,
    value: totalcontrol_link::record::Value,
) -> Option<totalcontrol_link::record::Value> {
    records.insert(key, value)
}

/// Settle provisional writes against one Ack.
/// Applied keeps the provisional values. Refused rolls back
/// only keys still holding the provisional value.
fn handle_ack(
    records: &mut BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
    shared: &Arc<Mutex<Shared>>,
    model: &str,
    profile: Option<ProfileId>,
    writes: &mut WriteState,
    ack: &totalcontrol_link::Ack,
) {
    use totalcontrol_link::AckOutcome;
    let Some(pos) = writes.pending.iter().position(|(id, _)| *id == ack.request_id) else {
        return;
    };
    let (_, entries) = writes.pending.remove(pos);
    if trace() {
        eprintln!(
            "link ACK req={} outcome={:?} revision={} reason={:?}",
            ack.request_id, ack.outcome, ack.revision, ack.reason
        );
    }
    if matches!(ack.outcome, AckOutcome::Refused) {
        for (key, provisional, previous) in entries {
            if records.get(&key) == Some(&provisional) {
                match previous {
                    Some(value) => {
                        records.insert(key, value);
                    }
                    None => {
                        records.remove(&key);
                    }
                }
            }
        }
        publish(shared, model, profile, records);
    }
}

fn drain_writes(
    inbox: &Arc<crate::device_service::CommandInbox>,
    session: &Session,
    shared: &Arc<Mutex<Shared>>,
    state: &mut WriteState,
    model: &str,
    profile: Option<ProfileId>,
    confirmed: &mut BTreeMap<totalcontrol_link::record::Key, totalcontrol_link::record::Value>,
) {
    use crate::device_service::Command;
    let commands = inbox.drain();
    if commands.is_empty() {
        return;
    }
    if trace() {
        let kinds: Vec<&str> = commands
            .iter()
            .map(|c| match c {
                crate::device_service::Command::SetVolume(..) => "SetVolume",
                crate::device_service::Command::SetMute(..) => "SetMute",
                crate::device_service::Command::ApplyScene(_) => "ApplyScene",
                crate::device_service::Command::Run(_) => "Run",
                crate::device_service::Command::Stop => "Stop",
            })
            .collect();
        eprintln!("link DRAIN {} commands {:?} inbox={:p}", commands.len(), kinds, Arc::as_ptr(inbox));
    }
    // Output wire channels are display-addressed.
    // GUI channel ids are internal.
    let order = totalcontrol_link::addressing::DisplayOrder::for_profile(profile, model);
    let mut records: Vec<totalcontrol_link::record::Record> = Vec::new();
    let mut pending_actions: Vec<RecorderAction> = Vec::new();
    let mut gesture_key: Option<GestureKey> = None;
    for command in commands {
        match command {
            Command::SetVolume(channel, output, value) => {
                use totalcontrol_core::ChannelId;
                gesture_key = Some(GestureKey::Fader(
                    match channel {
                        ChannelId::Input(_) => 0,
                        ChannelId::Playback(_) => 1,
                        ChannelId::Output(_) => 2,
                    },
                    match channel {
                        ChannelId::Input(i) | ChannelId::Playback(i) | ChannelId::Output(i) => i,
                    },
                    output,
                ));
                records.push(volume_record(channel, output, value, &order));
            }
            Command::SetMute(channel, mute) => {
                records.push(mute_record(channel, mute, &order));
            }
            Command::ApplyScene(_) => {
                note_once(shared, state, "Scene apply arrives in slice 3.");
            }
            Command::Run(f) => {
                let mut rec = match profile {
                    Some(id) => Recorder::for_profile(id),
                    None => Recorder::new(model),
                };
                rec.seed_cell_flags(
                    &confirmed
                        .iter()
                        .map(|(k, v)| (*k, *v))
                        .collect::<Vec<_>>(),
                );
                let mut handle = DeviceHandle::Recorder(rec);
                f(&mut handle);
                if let DeviceHandle::Recorder(rec) = handle {
                    // A continuous Run edit (EQ-band drag, dynamics knob,
                    // gain, width) targets one control; give it a gesture
                    // key so its ticks coalesce into one undo entry instead
                    // of one entry per tick.
                    if gesture_key.is_none() {
                        gesture_key = gesture_key_for_records(&rec.records);
                    }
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
        let request_id = state.next_request;
        // Provisional apply: show our own write at once.
        // The echo delta confirms it. A refusal rolls back.
        let mut pending_entries = Vec::with_capacity(records.len());
        for (k, v) in &records {
            let previous = records_map_insert(confirmed, *k, *v);
            pending_entries.push((*k, *v, previous));
        }
        state.pending.push((request_id, pending_entries));
        publish(shared, model, profile, confirmed);
        trace_records(&format!("SEND req={request_id} gesture={}", state.gesture_id), &records);
        let _ = session.send_set_batch(&records, request_id, state.gesture_id, false);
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
            RecorderAction::RecallAmount { db } => {
                let _ = session.send_action(
                    "set_recall_amount",
                    serde_json::json!({ "db": db }),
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
                    serde_json::json!({ "blob_hex": totalcontrol_link::recorder::hex_encode(&blob) }),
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


#[cfg(test)]
mod tests {

    #[test]
    fn mock_handle_maps_every_canonical_model() {
        for name in [
            "Fireface UCX", "Fireface UC", "Babyface-classic", "Babyface Pro",
            "Babyface Pro FX", "Fireface UFX", "Fireface UFX II",
            "Fireface UFX III", "Fireface UCX II", "Fireface UFX+",
            "Fireface 802", "Fireface UC II", "MADIface Pro", "MADIface USB",
            "Digiface USB", "Digiface AES", "Digiface Dante",
            "Digiface Ravenna", "Multiface III", "Multiface Dante",
        ] {
            let handle = super::mock_handle(name);
            let crate::app::DeviceHandle::Mock(mock) = &handle else {
                panic!("{name} opens as a mock");
            };
            assert_eq!(mock.model_name(), format!("{name} (mock)"), "{name}");
            let suffixed = super::mock_handle(&format!("{name} (mock)"));
            let crate::app::DeviceHandle::Mock(mock) = &suffixed else {
                panic!("{name} (mock) opens as a mock");
            };
            assert_eq!(mock.model_name(), format!("{name} (mock)"), "{name} (mock)");
        }
    }
    use super::*;
    use totalcontrol_core::RmeDevice;

    #[test]
    fn served_info_carries_no_mock_card_id() {
        // The mock topology capture names its card `FirefaceUC`; the
        // served unit's real ALSA id is `Fireface` and arrives on the
        // midi plane. The mirror must not present the topology name.
        let ack = totalcontrol_link::payload::HelloAck {
            version_major: 1,
            version_minor: 0,
            session_id: 1,
            epoch: 1,
            revision: 1,
            device: totalcontrol_link::payload::DeviceIdentity {
                model: "Fireface UC".to_string(),
                serial: String::new(),
                mock: false,
                incompatible: false,
                profile_id: None,
                firmware: None,
                hardware_revision: None,
            },
            present_units: Vec::new(),
            endpoint: String::new(),
            capabilities: serde_json::Value::Null,
            user_name: String::new(),
            rights: "full".to_string(),
            scope_pairs: Vec::new(),
            users: Vec::new(),
        };
        let info = served_info(
            &ack,
            "Fireface UC",
            Some(totalcontrol_core::profile::ProfileId::UcPc),
        );
        assert!(info.card_id.is_empty(), "served card id stays empty: {:?}", info.card_id);
        assert!(!info.is_mock);
    }

    #[test]
    fn meter_frames_write_linear_levels_to_the_bus() {
        // The bus carries linear amplitudes, like the device
        // service writes.  A -6 dB frame level must land as ~0.5,
        // not as -6.0 (which every canvas draws at the floor).
        assert!((db_to_linear(-6.0) - 0.5012).abs() < 0.001);
        assert_eq!(db_to_linear(0.0), 1.0);
        assert_eq!(db_to_linear(f32::NEG_INFINITY), 0.0);
        assert_eq!(db_to_linear(-200.0), 0.0);

        let bus = Arc::new(Mutex::new(crate::device_service::MeterSnapshot::default()));
        let mut channels: Vec<totalcontrol_link::payload::MeterChannel> =
            (0..56).map(|_| totalcontrol_link::payload::MeterChannel::default()).collect();
        for c in &mut channels {
            c.rms_db = -200.0;
            c.peak_db = -200.0;
        }
        channels[0].rms_db = -6.0;
        channels[0].peak_db = 0.0;
        channels[18].rms_db = -20.0;
        channels[36].rms_db = -12.0;
        channels[42].rms_db = -20.0;
        channels[54].rms_db = -20.0;
        channels[54].peak_db = 0.0;
        channels[55].rms_db = -20.0;
        channels[55].peak_db = -20.0;
        channels[55].over = true;
        let frame = totalcontrol_link::payload::MeterFrame { epoch: 1, seq: 1, channels, post_channels: Vec::new() };
        let order = totalcontrol_link::addressing::DisplayOrder::for_model("Fireface UCX");
        write_meters(
            &bus,
            &frame,
            &order,
            crate::widgets::fader::MeterBallistics::TOTALMIX_REFERENCE,
        );
        let snap = bus.lock().unwrap();
        assert!((snap.inputs[0] - 0.5012).abs() < 0.001, "input 0 linear");
        assert_eq!(snap.input_peaks[0], 1.0);
        assert!((snap.playbacks[0] - 0.1).abs() < 0.001, "playback 0 linear");
        // Frame output 0 is display AN 1 left; internal channel 2
        // on the UCX.  Frame output 6 is display Phones left;
        // internal channel 0.
        assert!((snap.outputs[2] - 0.2512).abs() < 0.001, "AN1 left at internal 2");
        assert!((snap.outputs[0] - 0.1).abs() < 0.001, "Phones left at internal 0");
        assert!(snap.active, "a live level holds the bus active");
        // Channel 0 peaked at 0.0 dBFS: the generic over law lights
        // its OVR even though the frame carried no over flag.
        assert_eq!(snap.input_ovr.map(|flags| flags[0]), Some(true));
        assert_eq!(snap.playback_ovr.map(|flags| flags[0]), Some(false));
        // Both FX bars carry their overload through the same law:
        // In by the peak threshold, Out by the frame's own flag.
        assert_eq!(snap.fx_overload, [true, true]);
    }

    #[test]
    fn client_publishes_the_raw_peak_word() {
        // The snapshot carries the frame's raw peak: a peak followed by
        // silence publishes the silence. The canvas owns the peak
        // line's hold and fall from there (`advance_bus`).
        let bus = Arc::new(Mutex::new(crate::device_service::MeterSnapshot::default()));
        let silent = |peak_db: f32| {
            let mut channels: Vec<totalcontrol_link::payload::MeterChannel> =
                (0..56).map(|_| totalcontrol_link::payload::MeterChannel::default()).collect();
            for c in &mut channels {
                c.rms_db = -200.0;
                c.peak_db = -200.0;
            }
            channels[0].peak_db = peak_db;
            channels[0].rms_db = peak_db;
            totalcontrol_link::payload::MeterFrame { epoch: 1, seq: 1, channels, post_channels: Vec::new() }
        };
        let order = totalcontrol_link::addressing::DisplayOrder::for_model("Fireface UCX");
        let ballistics = crate::widgets::fader::MeterBallistics::TOTALMIX_REFERENCE;
        write_meters(&bus, &silent(0.0), &order, ballistics);
        {
            let snap = bus.lock().unwrap();
            assert_eq!(snap.input_peaks[0], 1.0, "the peak word at full scale");
            assert!(snap.active, "a live level holds the bus active");
        }
        write_meters(&bus, &silent(-200.0), &order, ballistics);
        let snap = bus.lock().unwrap();
        assert!(snap.input_peaks[0] < 0.001, "silence publishes silence, got {}", snap.input_peaks[0]);
    }

    #[test]
    fn client_publishes_the_post_fx_tap_alongside_the_standard() {
        let bus = Arc::new(Mutex::new(crate::device_service::MeterSnapshot::default()));
        let silent = |post: bool| {
            let mut channels: Vec<totalcontrol_link::payload::MeterChannel> =
                (0..56).map(|_| totalcontrol_link::payload::MeterChannel::default()).collect();
            for c in &mut channels {
                c.rms_db = -200.0;
                c.peak_db = -200.0;
            }
            channels[0].rms_db = -20.0;
            channels[0].peak_db = -20.0;
            let post_channels = if post { channels.clone() } else { Vec::new() };
            let mut frame = totalcontrol_link::payload::MeterFrame {
                epoch: 1,
                seq: 1,
                channels,
                post_channels,
            };
            if post {
                frame.post_channels[0].rms_db = -6.0;
                frame.post_channels[0].peak_db = -1.0;
                frame.post_channels[36].rms_db = -12.0;
            }
            frame
        };
        let order = totalcontrol_link::addressing::DisplayOrder::for_model("Fireface UCX");
        let ballistics = crate::widgets::fader::MeterBallistics::TOTALMIX_REFERENCE;
        write_meters(&bus, &silent(true), &order, ballistics);
        {
            let snap = bus.lock().unwrap();
            assert!(snap.post_fx_available, "a frame with post channels offers the tap");
            assert!((snap.inputs[0] - 0.1).abs() < 0.001, "standard input stays standard");
            assert!((snap.inputs_post[0] - 0.5012).abs() < 0.001, "post input is the post tap");
            assert!((snap.input_peaks_post[0] - 0.8913).abs() < 0.001, "post peak word");
            // Frame post output 0 is display AN 1 left: internal 2.
            assert!((snap.outputs_post[2] - 0.2512).abs() < 0.001, "post output remapped");
        }
        write_meters(&bus, &silent(false), &order, ballistics);
        let snap = bus.lock().unwrap();
        assert!(!snap.post_fx_available, "a frame without post channels hides the tap");
        assert_eq!(snap.inputs_post[0], 0.0, "the post arrays clear");
    }

    #[test]
    fn client_ballistics_follow_the_served_model_and_vu_release() {
        assert_eq!(
            ballistics_for_profile(Some(ProfileId::UcPc), "Fireface UC"),
            crate::widgets::fader::MeterBallistics::TOTALMIX_UC
        );
        assert_eq!(
            ballistics_for_profile(Some(ProfileId::UcAp), "Fireface UC"),
            crate::widgets::fader::MeterBallistics::TOTALMIX_UC
        );
        assert_eq!(
            ballistics_for_profile(Some(ProfileId::UcxIf0), "Fireface UCX"),
            crate::widgets::fader::MeterBallistics::TOTALMIX_REFERENCE
        );
        // An older peer without a profile id resolves by exact
        // model name through the core profile table.
        assert_eq!(
            ballistics_for_profile(None, "Fireface UC"),
            crate::widgets::fader::MeterBallistics::TOTALMIX_UC
        );
        assert_eq!(hello().meter_hz, CLIENT_METER_HZ);
        assert_eq!(CLIENT_METER_HZ, 30);
    }

    #[test]
    fn solo_at_through_the_device_handle_records_cell_flags() {
        // The strip S path: Mirror forwards set_solo_at as a Run
        // closure onto a Recorder handle.  The handle must forward
        // the pair to the Recorder; the trait default would call
        // set_solo and record nothing.  Internal pair 0 is the
        // Phones pair: display destination blocks 6 and 7.
        let mut handle = DeviceHandle::Recorder(Recorder::new("Fireface UCX"));
        handle
            .set_solo_at(totalcontrol_core::ChannelId::Input(0), 0, true)
            .unwrap();
        let DeviceHandle::Recorder(rec) = handle else { panic!("recorder") };
        assert_eq!(rec.records.len(), 2);
        assert_eq!(
            rec.records[0],
            totalcontrol_link::payload::cell_record(6, 0, false, 2, 64.0)
        );
        assert_eq!(
            rec.records[1],
            totalcontrol_link::payload::cell_record(7, 0, false, 2, 64.0)
        );
    }

    #[test]
    fn talkback_config_through_the_device_handle_records_all_five_chan3_fields() {
        // The Control Room Settings path: Mirror queues set_talkback_with
        // onto a Recorder handle. The handle must forward to the
        // Recorder so source, dims and listenback reach the server
        // instead of being dropped by the inherent dispatch.
        let config = totalcontrol_core::TalkbackConfig {
            source: Some(2),
            dim_db: -12.0,
            listenback: Some(4),
            listenback_dim_db: -9.0,
        };
        let mut handle = DeviceHandle::Recorder(Recorder::new("Fireface UCX"));
        handle.set_talkback_with(true, &config).unwrap();
        let DeviceHandle::Recorder(rec) = handle else { panic!("recorder") };
        let expected = |property: u16, value: f32| {
            totalcontrol_link::payload::block3_record(property, value)
        };
        assert_eq!(
            rec.records,
            [
                expected(0x0028, 2.0),
                expected(0x002a, -12.0),
                expected(0x0029, 4.0),
                expected(0x002b, -9.0),
                expected(0x0027, 1.0),
            ]
        );
    }

    #[test]
    fn handwritten_setters_through_the_device_handle_reach_the_recorder() {
        // The remaining hand-written DeviceHandle setters follow the
        // same law as talkback: a Recorder handle forwards, never drops.
        let mut handle = DeviceHandle::Recorder(Recorder::new("Fireface UCX"));
        handle.set_input_ms_proc(1, true).unwrap();
        handle.set_playback_ms_proc(2, false).unwrap();
        handle.set_talkback_receive(0, true).unwrap();
        handle.set_line_in_ref(3).unwrap();
        handle.set_line_out_ref(4).unwrap();
        handle.set_phones_ref(5).unwrap();
        handle.set_line_in_ref_58(6).unwrap();
        handle.set_spdif_professional(true).unwrap();
        handle.set_word_clock_single_speed(true).unwrap();
        handle.set_word_clock_termination(false).unwrap();
        let DeviceHandle::Recorder(rec) = handle else { panic!("recorder") };
        assert_eq!(
            rec.records[0],
            totalcontrol_link::payload::channel_record(0, 1, 0x0008, 1.0)
        );
        assert_eq!(
            rec.records[1],
            totalcontrol_link::payload::channel_record(1, 2, 0x0008, 0.0)
        );
        assert_eq!(
            rec.records[2],
            totalcontrol_link::payload::channel_record(2, 6, 0x0011, 0.0)
        );
        assert_eq!(rec.records.len(), 3);
        let audio: Vec<_> = rec
            .actions
            .iter()
            .map(|a| match a {
                RecorderAction::AudioSetting(v) => v.clone(),
                _ => panic!("audio-setting action expected"),
            })
            .collect();
        assert_eq!(
            audio,
            [
                serde_json::json!({ "line_in_ref": 3 }),
                serde_json::json!({ "line_out_ref": 4 }),
                serde_json::json!({ "phones_ref": 5 }),
                serde_json::json!({ "line_in_ref_58": 6 }),
                serde_json::json!({ "spdif_professional": true }),
                serde_json::json!({ "word_clock_single_speed": true }),
                serde_json::json!({ "word_clock_termination": false }),
            ]
        );
    }

    #[test]
    fn gui_output_writes_use_display_channels() {
        // Internal pair 0 (Phones) is display pair 3 on the UCX.
        let order = totalcontrol_link::addressing::DisplayOrder::for_model("Fireface UCX");
        assert_eq!(
            volume_record(totalcontrol_core::ChannelId::Output(0), 0, 1.0, &order),
            totalcontrol_link::payload::fader_record(6, 0, 0.0)
        );
        assert_eq!(
            mute_record(totalcontrol_core::ChannelId::Output(0), true, &order),
            totalcontrol_link::payload::channel_record(2, 6, 0x0002, 1.0)
        );
        assert_eq!(
            mute_record(totalcontrol_core::ChannelId::Output(1), true, &order),
            totalcontrol_link::payload::channel_record(2, 7, 0x0002, 1.0)
        );
    }

    #[test]
    fn a_mic_send_into_ph_uses_the_display_destination() {
        // sel_out 0 is the Phones pair internally; display pair 3.
        // The wire destination byte is 2 + display_pair*2 = 8.
        let order = totalcontrol_link::addressing::DisplayOrder::for_model("Fireface UCX");
        let (key, _) = volume_record(totalcontrol_core::ChannelId::Input(0), 0, 1.0, &order);
        let mut expected = totalcontrol_link::payload::cell_level_record(6, 0, false, 0.0).0;
        expected[3] = 0x40 | ((((0u8).count_ones() ^ 6u16.count_ones()) & 1) as u8) << 7;
        assert_eq!(key[0], 0);
        assert_eq!(key[1], 8, "destination byte must be display pair 3");
        assert_eq!(key[2], 0, "source is mic 1");
    }

    #[test]
    fn recorder_output_writes_use_display_channels() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_output_volume(0, 0, 1.0).unwrap();
        rec.set_output_mute(0, 1, true).unwrap();
        let DeviceHandle::Recorder(rec) = DeviceHandle::Recorder(rec) else {
            panic!("recorder");
        };
        assert!(rec
            .records
            .contains(&totalcontrol_link::payload::fader_record(6, 0, 0.0)));
        assert!(rec.records.contains(
            &totalcontrol_link::payload::channel_record(2, 7, 0x0002, 1.0)
        ));
    }

    #[test]
    fn publish_parses_served_group_flags() {
        use totalcontrol_link::record::f32_value;
        let init = client("/nonexistent/tcg-publish-test.sock");
        let shared = init.handle.shared.clone();
        let mut records = std::collections::BTreeMap::new();
        // Served encodings (serialize::block3_key): property 3 carries
        // the parity group bit, property 7 does not.
        records.insert([0x03, 0x00, 0x00, 0xb0], f32_value(1.0));
        records.insert([0x07, 0x00, 0x00, 0x30], f32_value(1.0));
        records.insert([0x0b, 0x00, 0x00, 0x30], f32_value(1.0));
        publish(&shared, "Fireface UCX", Some(ProfileId::UcxIf0), &records);
        let shared = shared.lock().unwrap();
        assert!(shared.groups_mute.1[0], "M1 flag parsed");
        assert!(shared.groups_solo.1[0], "S1 flag parsed");
        assert!(shared.groups_fader.1[0], "F1 flag parsed");
    }

    #[test]
    fn gesture_key_of_an_eq_curve_drag_is_the_channel() {
        // One EqBandPoint tick writes freq+gain through the Recorder.
        // Every tick of the drag must derive the same key so the server
        // journals the whole drag as one undo entry.
        let mut tick = Recorder::new("Fireface UCX");
        tick.set_eq_band_freq(0, 1, 500).unwrap();
        tick.set_eq_band_gain(0, 1, -6.0).unwrap();
        assert_eq!(
            gesture_key_for_records(&tick.records),
            Some(GestureKey::Channel(0, 0))
        );
        let mut next = Recorder::new("Fireface UCX");
        next.set_eq_band_freq(0, 1, 620).unwrap();
        next.set_eq_band_gain(0, 1, -4.5).unwrap();
        assert_eq!(
            gesture_key_for_records(&next.records),
            gesture_key_for_records(&tick.records),
            "the next tick of the same drag keeps the gesture"
        );
        let mut other = Recorder::new("Fireface UCX");
        other.set_eq_band_gain(1, 1, -4.5).unwrap();
        assert_ne!(
            gesture_key_for_records(&other.records),
            gesture_key_for_records(&tick.records),
            "another channel is another gesture"
        );
        // Channel records key on their block and channel, group bit aside.
        let out = totalcontrol_link::payload::channel_record(2, 6, 0x001b, -3.0);
        assert_eq!(gesture_key_for_records(&[out]), Some(GestureKey::Channel(2, 6)));
        assert_eq!(gesture_key_for_records(&[]), None);
    }

    #[test]
    fn gesture_key_of_a_cell_write_is_its_cell() {
        // Cell records key on (source block, source, destination byte),
        // matching the SetVolume gesture key for the same control.
        let phones = totalcontrol_link::payload::cell_level_record(6, 0, false, -6.0);
        assert_eq!(gesture_key_for_records(&[phones]), Some(GestureKey::Fader(0, 0, 8)));
        let playback = totalcontrol_link::payload::cell_level_record(6, 2, true, -6.0);
        assert_eq!(gesture_key_for_records(&[playback]), Some(GestureKey::Fader(1, 2, 8)));
        let main = totalcontrol_link::payload::main_level_record(1, false, 0.0);
        assert_eq!(gesture_key_for_records(&[main]), Some(GestureKey::Fader(0, 1, 0)));
    }

    #[test]
    fn publish_derives_connected_from_served_presence() {
        let init = client("/nonexistent/tcg-connected-test.sock");
        let shared = init.handle.shared.clone();
        let records = std::collections::BTreeMap::new();
        // Link up, nothing served (unit powered off): disconnected.
        publish(&shared, "Fireface UCX", Some(ProfileId::UcxIf0), &records);
        assert!(!shared.lock().unwrap().connected, "no served unit is disconnected");
        // A served unit makes the same publication connected.
        {
            let mut guard = shared.lock().unwrap();
            guard.served = Some(totalcontrol_link::payload::DeviceIdentity {
                model: "Fireface UCX".to_string(),
                serial: String::new(),
                mock: false,
                incompatible: false,
                profile_id: Some(ProfileId::UcxIf0.label().to_string()),
                firmware: None,
                hardware_revision: None,
            });
        }
        publish(&shared, "Fireface UCX", Some(ProfileId::UcxIf0), &records);
        assert!(shared.lock().unwrap().connected, "a served unit is connected");
    }

    #[test]
    fn recorder_translates_setters_to_records() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_phantom(0, true).unwrap();
        rec.set_input_pair_linked(1, false).unwrap();
        let mut handle = DeviceHandle::Recorder(rec);
        // A closure through the recorder device handle records too.
        handle.set_autoset(1, true).unwrap();
        let DeviceHandle::Recorder(rec) = handle else { panic!("recorder") };
        assert_eq!(rec.records.len(), 3);
        assert_eq!(rec.records[0], totalcontrol_link::payload::channel_record(0, 0, 0x000d, 1.0));
        assert_eq!(rec.records[1], totalcontrol_link::payload::channel_record(0, 2, 0x0000, 0.0));
        assert_eq!(rec.records[2], totalcontrol_link::payload::channel_record(0, 1, 0x0010, 1.0));
    }
}
