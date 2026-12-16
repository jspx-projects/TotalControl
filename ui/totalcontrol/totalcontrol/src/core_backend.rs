//! The device backend: `totalcontrol-core` behind the server's trait.
//!
//! The state blob is serialized from the live model, so one model serves the
//! Remote client today and the native front-ends later.

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use totalcontrol_core::audio_path::PcmOwner;
use totalcontrol_core::channel::InputLevel;
use totalcontrol_core::fireface::{dump::output_pair_label, protocol::ucx, UcxDump};
use totalcontrol_core::pw_clock;
use totalcontrol_core::{mock::MockDevice, ChannelId, MeterReading, RmeDevice, TalkbackConfig};
use totalcontrol_mixer::laws::{
    compile_row, resolve, Change, ChangeSet, Direction, LawContext, LawId, TransitionKind,
};

use crate::backend::Backend;
use crate::mixer_model::{
    Address, Authority, CellFlags, CellState, Destination, Family, FieldId, FieldValue, Hazard,
    MixerState, PathId, Persistence, Source, Storage, Sync, Value, ValueMeta, WriteOutcome,
};
use crate::live_state::{
    Block5Document, CellStoreDocument, HostDocument, HostFieldDocument, LinkLeafDocument,
    PresetDocument, RecordDocument, RuntimeDocument,
};
use crate::mixer_profile::{self, DeviceProfile};
use crate::mixer_projection;
use crate::reset_defaults;
use crate::meter;
use crate::record::{
    decode_records, encode_records, f32_value, value_f32, Key, Record, SEQUENCE_KEY, SESSION_ID_KEY,
};
use crate::serialize;
use crate::device_gate::DeviceGate;
use crate::write_plan::{WriteOp, WritePlan};

/// Resolve one transition to its row and compile the law order.
///
/// This is the single law application point: every action resolves its
/// transition here instead of calling individual laws.  A missing or
/// non-compiling row fails closed.
fn compiled_law_order(
    kind: TransitionKind,
    direction: Direction,
    context: LawContext,
) -> Option<Vec<LawId>> {
    match resolve(kind, direction, context) {
        Ok(row) => match compile_row(row) {
            Ok(order) => Some(order),
            Err(error) => {
                log::warn!("{kind:?} law row does not compile: {error:?}");
                None
            }
        },
        Err(error) => {
            log::warn!("{kind:?} law row is missing: {error:?}");
            None
        }
    }
}

/// The Main Out level the monitor pass writes, `DAT_1401cb100`.
const RESET_MAIN_OUT_DB: f32 = -10.0;
/// Reset monitor levels from the host monitor pass (reset_mix.c:830-904):
/// MainB takes the same -10 dB constant as Main; Phones take -20 dB.
const RESET_MAIN_B_DB: f32 = -10.0;
const RESET_PHONES_DB: f32 = -20.0;

/// One matrix cell: the three served leaves plus whether the host state
/// builder serves it at all.  A cell that is not materialised keeps its value
/// for the link normalisation but is not emitted as a record.
/// A saved odd-member strip for an odd-addressed join (see
/// `copy_typed_strip_to_partner` callers in `link_store_law`).
enum SavedStrip {
    Input(totalcontrol_core::InputChannel),
    Playback(totalcontrol_core::PlaybackChannel),
    Output(totalcontrol_core::OutputChannel),
}

#[derive(Clone, Copy, Debug)]
struct CellValue {
    level: f32,
    pan: f32,
    flags: f32,
    materialised: bool,
}

impl Default for CellValue {
    fn default() -> Self {
        Self {
            level: 0.0,
            pan: 0.0,
            flags: 0.0,
            materialised: false,
        }
    }
}

/// The persisted reference-group values used by a typed load.
#[derive(Clone, Copy, Default)]
struct ReferenceGroupValues {
    line_in_ref: Option<u16>,
    line_in_ref_58: Option<u16>,
    line_out_ref: Option<u16>,
    phones_ref: Option<u16>,
}

impl ReferenceGroupValues {
    fn from_mixer(mixer: &MixerState) -> Self {
        Self {
            line_in_ref: setting_number(mixer, FieldId::LineInRef),
            line_in_ref_58: setting_number(mixer, FieldId::LineInRef_58),
            line_out_ref: setting_number(mixer, FieldId::LineOutRef),
            phones_ref: setting_number(mixer, FieldId::PhonesRef),
        }
    }
}

fn setting_number(mixer: &MixerState, field: FieldId) -> Option<u16> {
    match mixer.settings.fields.get(&field)?.value {
        Value::Number(value) => Some(value.round().clamp(0.0, 255.0) as u16),
        _ => None,
    }
}

/// A field added after the typed store existed.
///
/// A document written before the field was typed has no value for it.  The
/// unit's snapshot is the only baseline; a model default would invent a
/// difference and then overwrite the unit.
fn is_seeded_field(field: FieldId) -> bool {
    matches!(
        field,
        FieldId::Record
            | FieldId::LineInRef
            | FieldId::LineInRef_58
            | FieldId::LineOutRef
            | FieldId::PhonesRef
            | FieldId::ReverbEnabled
            | FieldId::ReverbType
            | FieldId::ReverbPreDelay
            | FieldId::ReverbLowCut
            | FieldId::ReverbHighCut
            | FieldId::ReverbAttack
            | FieldId::ReverbHold
            | FieldId::ReverbRelease
            | FieldId::ReverbRoomScale
            | FieldId::ReverbTime
            | FieldId::ReverbHighDamp
            | FieldId::ReverbSmoothness
            | FieldId::ReverbVolume
            | FieldId::ReverbWidth
            | FieldId::EchoEnabled
            | FieldId::EchoType
            | FieldId::EchoDelay
            | FieldId::EchoFeedback
            | FieldId::EchoHighCut
            | FieldId::EchoVolume
            | FieldId::EchoWidth
    )
}

/// Fill seeded fields the document does not carry from the unit snapshot.
///
/// A field the document carries always wins.  The merge never invents a
/// cell or a host store.
fn merge_seed_fields(mixer: &mut MixerState, seed: &MixerState) {
    for (id, channel) in &seed.channels {
        // Do not create a channel the document omitted; presence is the
        // document's decision and materialize handles the absent rows.
        let Some(target) = mixer.channels.get_mut(id) else {
            continue;
        };
        for (field, value) in &channel.fields {
            if is_seeded_field(*field) {
                target
                    .fields
                    .entry(*field)
                    .or_insert_with(|| value.clone());
            }
        }
    }
    for (field, value) in &seed.settings.fields {
        if is_seeded_field(*field) {
            mixer
                .settings
                .fields
                .entry(*field)
                .or_insert_with(|| value.clone());
        }
    }
    for (field, value) in &seed.monitor.global.fields {
        if is_seeded_field(*field) {
            mixer
                .monitor
                .global
                .fields
                .entry(*field)
                .or_insert_with(|| value.clone());
        }
    }
}

/// One side of a split destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MixSide {
    Left,
    Right,
}

/// One decoded input-mix record.
#[derive(Clone, Copy, Debug)]
enum InputMixShape {
    Off,
    Normal {
        level_tenths: i16,
        pan: i8,
    },
    Split {
        left_tenths: i16,
        right_tenths: i16,
    },
}

/// One hardware-input send whose unit record the startup comparison checks.
///
/// The unit stores one record for each hardware input into each output pair.
/// A linked source pair is one target with two records; a split source is one
/// target per channel.
#[derive(Clone, Copy, Debug)]
enum InputMixTarget {
    /// One record for one hardware input.
    Mono {
        input: usize,
        /// Internal output pair (0 = Phones, 1 = AN 1/2).
        pair: usize,
        /// Server cell destination.
        dest: usize,
        /// Output channel whose trim applies; `None` leaves the gain untrimmed.
        trim_output: Option<usize>,
        /// The cell carries the split-destination `+6.02 dB` display offset.
        split_offset: bool,
        /// Whether the record carries a comparable pan word.
        compare_pan: bool,
        /// A split-destination side read from a split-shape record.
        split_side: Option<MixSide>,
    },
    /// Two records for one linked hardware-input pair.
    Pair {
        even: usize,
        odd: usize,
        pair: usize,
        dest: usize,
        trim_even: usize,
        trim_odd: usize,
    },
}

/// One cell the input-mix inverse law derives from the unit records.
#[derive(Clone, Copy, Debug)]
struct InputMixAdoption {
    input: usize,
    dest: usize,
    level: f32,
    pan: Option<f32>,
}

/// One written cell whose leaf the action confirms from the device.
#[derive(Clone, Copy, Debug)]
struct CellConfirm {
    family: Family,
    index: usize,
    dest: usize,
}

/// The values one Cell transaction carries from its store law into the
/// mirror, Main and reconcile laws.
#[derive(Clone, Debug)]
struct CellLawContext {
    source_block: u8,
    source: usize,
    dest: usize,
    field: u16,
    number: f32,
    linked: bool,
    split: bool,
    fader_old: Option<f32>,
    source_indexes: Vec<usize>,
}

/// The outcome of the Cell store law before the derived laws run.
struct CellStoreOutcome {
    handled: bool,
    continuation: Option<CellLawContext>,
}

/// The device writes and read-back confirmations of one semantic write.
#[derive(Clone, Debug, Default)]
struct WriteAction {
    plan: WritePlan,
    cells: Vec<CellConfirm>,
    /// The semantic record that emitted each plan step, in plan order.  A
    /// scene apply uses it to report the failed address.
    op_keys: Vec<Key>,
    /// The write changes the derived Main display row.
    derived: bool,
}

/// Validate a typed mixer against a device profile before any write.
///
/// The check rejects a document that cannot describe this device: an unknown
/// channel, a cell on an unknown destination, an unknown field, a field used
/// in the wrong scope or family, a value of the wrong shape, or a non-finite
/// number.  Range clamping remains the load path's job, so a saved value
/// outside the device range is accepted and clamped later.
pub fn validate_mixer(
    mixer: &MixerState,
    profile: &DeviceProfile,
) -> Result<(), String> {
    use crate::mixer_model::{field, FieldKind, Scope};

    let present = |id: &crate::mixer_model::ChannelId| {
        profile.channels.iter().any(|channel| channel.id == *id)
    };
    let check_value = |name: &str, field_id: FieldId, kind: FieldKind, value: &Value| {
        if matches!(value, Value::Flags(_)) {
            return if field_id == FieldId::CellFlags {
                Ok(())
            } else {
                Err(format!("{name}: a flag word is not valid for {field_id:?}"))
            };
        }
        let ok = match kind {
            FieldKind::Bool => matches!(value, Value::Bool(_)),
            FieldKind::Label => matches!(value, Value::Text(_)),
            _ => match value {
                Value::Number(number) => number.is_finite(),
                _ => false,
            },
        };
        if ok {
            Ok(())
        } else {
            Err(format!("{name}: value {value:?} does not match {kind:?}"))
        }
    };

    for (id, channel) in &mixer.channels {
        if !present(id) {
            return Err(format!("channel {id:?} is not in the profile"));
        }
        for (field_id, field_value) in &channel.fields {
            let Some(spec) = field(*field_id) else {
                return Err(format!("channel {id:?}: unknown field {field_id:?}"));
            };
            if !spec.scopes.contains(&Scope::Channel) || !spec.families.contains(&id.family) {
                return Err(format!(
                    "channel {id:?}: field {field_id:?} is not valid for this scope"
                ));
            }
            check_value(&format!("channel {id:?} {field_id:?}"), *field_id, spec.kind, &field_value.value)?;
        }
    }

    for ((source, destination), cell) in &mixer.cells {
        let source_id = match source {
            crate::mixer_model::Source::Channel(id) => id,
        };
        if source_id.family == Family::Output || !present(source_id) {
            return Err(format!("cell source {source_id:?} is not a present input or playback"));
        }
        if let Destination::Output(id) = destination {
            if id.family != Family::Output || !present(id) {
                return Err(format!("cell destination {id:?} is not a present output"));
            }
        }
        for (field_id, field_value) in [
            (FieldId::CellLevel, &cell.level),
            (FieldId::CellPan, &cell.pan),
            (FieldId::CellFlags, &cell.flags),
        ] {
            let Some(spec) = field(field_id) else {
                return Err(format!("cell: unknown field {field_id:?}"));
            };
            check_value(&format!("cell {source:?} {destination:?} {field_id:?}"), field_id, spec.kind, &field_value.value)?;
        }
    }

    for (field_id, field_value) in &mixer.settings.fields {
        let Some(spec) = field(*field_id) else {
            return Err(format!("setting: unknown field {field_id:?}"));
        };
        if !spec.scopes.contains(&Scope::Setting) {
            return Err(format!("setting: field {field_id:?} is not a setting"));
        }
        check_value(&format!("setting {field_id:?}"), *field_id, spec.kind, &field_value.value)?;
    }

    for (path, channel) in &mixer.monitor.paths {
        for (field_id, field_value) in &channel.fields {
            let Some(spec) = field(*field_id) else {
                return Err(format!("monitor {path:?}: unknown field {field_id:?}"));
            };
            if !spec.scopes.contains(&Scope::Monitor) {
                return Err(format!("monitor {path:?}: field {field_id:?} is not a monitor field"));
            }
            check_value(&format!("monitor {path:?} {field_id:?}"), *field_id, spec.kind, &field_value.value)?;
        }
    }

    Ok(())
}

fn typed_link(mixer: &MixerState, id: crate::mixer_model::ChannelId) -> bool {
    mixer
        .channels
        .get(&id)
        .and_then(|channel| channel.fields.get(&FieldId::Link))
        .map(|field| matches!(field.value, Value::Bool(true)))
        .unwrap_or(false)
}

fn push_link_records(
    records: &mut Vec<Record>,
    block: u8,
    pair: usize,
    linked: bool,
    channels: usize,
) {
    let left = pair * 2;
    for channel in [left, left + 1] {
        if channel >= channels || (linked && channel % 2 == 1) {
            continue;
        }
        records.push((
            crate::state_map::channel_key(block, channel as u8, 0, 0),
            f32_value(if linked { 1.0 } else { 0.0 }),
        ));
    }
}

/// A backend over a device that implements [`RmeDevice`].
pub struct CoreBackend<D: RmeDevice + Send> {
    /// The device, owned by the gate. Every server write goes through
    /// `submit` (plans) or `submit_now` (immediate ops) on this field;
    /// reads deref to the device.
    device: DeviceGate<D>,
    /// The authoritative in-memory mixer state.  The first action slice
    /// (input mute) reads and writes this state; the remaining fields are
    /// still projected from the device.  Device-backed values are reconciled
    /// from the device read-back before they are served.
    state: MixerState,
    /// Typed state for channels and destinations absent from the current
    /// configuration.  It is retained, not served, and restored when the
    /// configuration makes the address present again.
    retained: MixerState,
    /// Host group memberships and enable flags.  The group override is a host
    /// layer over the per-channel individual values.
    groups: crate::groups::Groups,
    /// The six layout slots.  Each slot stores the hide state of every
    /// channel at the time of the store.  Layout state is host state and is
    /// not part of the mixer undo history.
    layouts: [Option<std::collections::BTreeMap<crate::mixer_model::ChannelId, f32>>; 6],
    /// Records the serializer does not produce yet, taken from a profile of
    /// the same unit.  They are static per device.
    extra: Vec<Record>,
    /// The sequence record the client uses to detect a state change.
    sequence: u32,
    /// A counter that changes when the durable live state changes.  The state
    /// saver uses it to avoid rebuilding and serializing a clean document.
    generation: u64,
    /// The record order of the loaded state.  The Remote client builds its
    /// channel list from the order of the records, so the served blob keeps
    /// the seed order instead of sorting by key.
    seed_order: Vec<Key>,
    /// Control Room External Input runtime state: on, source, gain dB.
    /// A single set key carries only one of them, so the server keeps the
    /// rest for the device call.
    ext_in: (bool, Option<usize>, f32),
    /// Control Room Solo/PFL mode: Live Mode (PFL replaces Solo) and
    /// Exclusive Solo/PFL.
    pfl_mode: bool,
    pfl_exclusive: bool,
    surround_51: bool,
    surround_71: bool,
    /// The authoritative cell store.  A key is
    /// `(source block, source channel, wire destination)`.  Destination 0 is
    /// the Main display row; hardware destinations start at 2.  The host
    /// model is a leaf store: the state builder serves these three values
    /// directly and does not project them from the device matrix.
    cells: std::collections::BTreeMap<(u8, u8, u8), CellValue>,
    /// When a Cell transition is running, the value of every touched cell
    /// before the laws ran.  The log becomes the cell change set.
    cell_undo: Option<std::collections::BTreeMap<(u8, u8, u8), Option<CellValue>>>,
    /// The stored field-0 leaf of every channel.  The pair link is displayed
    /// on the even channel, but both members carry their own leaf; the host
    /// copies the even fields to the odd member only while the pair is
    /// linked (`FUN_140009d10`).
    link_leaves: std::collections::BTreeMap<(u8, u8), bool>,
    /// Served channel leaves the typed device model does not own.  The host
    /// model is a leaf store; these fields (`Auto Set`, `Loopback`, `No Trim`,
    /// `Mirror To`, `Hide State`, `Layout Open`) have no device control but
    /// are served and reset like any other strip field.
    host_fields: std::collections::BTreeMap<[u8; 4], f32>,
    /// User labels by `(block, wire channel)`: the 16-byte name buffer the
    /// host serves in the channel name chunks.  An entry exists only after a
    /// label write or a state load; channels without one keep the projected
    /// factory or device name.
    name_buffers: std::collections::BTreeMap<(u8, u8), [u8; 16]>,
    /// The block-5 preset payload pool: `(family, slot) -> property -> value`.
    /// A store copies the live model values into a slot; a recall writes them
    /// back.  The pool is host state, not a served record.
    presets: std::collections::BTreeMap<(u8, u8), std::collections::BTreeMap<u16, f32>>,
    /// A saved state is being loaded: a link write stores the leaf without
    /// running the live transition.
    loading: bool,
    /// Main records whose state change must not appear in the returned delta.
    /// A hardware send updates the Main display in the served state but the
    /// host sends no Main record for it; the client rebuilds the display.
    suppress_delta: std::collections::BTreeSet<[u8; 4]>,
    /// The records last handed to the client, for the device-originated
    /// delta. `None` until the first poll seeds it.
    last_state: Option<std::collections::BTreeMap<[u8; 4], [u8; 4]>>,
    /// Whether the device state has been read and reconciled.  A hazard field
    /// is not written until this is true, so a reconnect or an unread device
    /// never authorizes a hazard write.
    device_state_known: bool,
    /// Whether cell seeding may import levels from the device model.
    /// Real hardware models carry default cell levels until the
    /// dump/stream fills them; importing those defaults at
    /// construction poisons the working cells (and the persisted
    /// document on the next save).  Mock devices are complete at
    /// construction and keep the import.
    seed_import_cells: bool,
    /// The committed 32-byte buffer of every block 5 slot, keyed by
    /// `(base, slot)`.
    block5: std::collections::BTreeMap<(u16, u16), [u8; 32]>,
    /// The one global block-5 name chunk buffer. A chunk-0 write zeroes
    /// it; a chunk-7 write commits the whole buffer to that key's slot.
    block5_pending: [u8; 32],
    /// The eight Remote snapshot slots: a complete live-state document
    /// per stored slot, encoded with the slots themselves emptied.
    snapshots: Vec<Option<Vec<u8>>>,
    /// The one-based slot last recalled; served as block-3 `0x0000`.
    snapshot_current: u32,
    /// Device operations and read-back confirmations collected for one
    /// semantic write.
    action: Option<WriteAction>,
    /// A typed load collects the record-write operations into one action and
    /// executes them after the primary pass.
    batch_action: bool,
    /// The semantic record currently being applied.  Plan steps carry it so a
    /// scene apply can name the failed address.
    current_key: Option<Key>,
    /// The outcome of the last semantic record, used to stop a scene apply at
    /// the first rejected write.
    last_action_outcome: WriteOutcome,
    /// The first record a load could not apply, if any.
    last_load_failure: Option<Key>,
    /// The number of transitions whose typed change set escaped its row.
    /// This is a diagnostics counter; a non-zero value is a defect.
    law_violations: u64,
    /// The addresses or rows of the last escaped change sets.
    law_violation_details: Vec<String>,
    /// Live channel records a typed load still applied through the legacy
    /// record path.  A gate test requires this to stay empty.
    typed_fallback_keys: Vec<Key>,
    /// A scene apply skips a record whose value equals the live state.
    scene_apply: bool,
    /// A group fader fan-out is running; do not recurse.
    group_fanout: bool,
    /// A solo group fan-out is running; do not recurse.
    solo_group_fanout: bool,
    /// The configuration the model was last reconciled against.
    present_signature: std::collections::BTreeSet<crate::mixer_model::ChannelId>,
    /// Undo journal: typed live-state documents, newest last.
    undo_stack: std::collections::VecDeque<Vec<u8>>,
    redo_stack: Vec<Vec<u8>>,
    /// The gesture (origin session, gesture id) whose first batch took
    /// the pending journal snapshot, while it is open.
    journal_gesture: Option<(u64, u64)>,
    /// Snapshot taken at gesture begin, consumed by its first change.
    journal_pending: Option<Vec<u8>>,
    /// True while an undo/redo load runs: its load pushes no entry.
    journal_suppressed: bool,
}

/// How far a scene apply reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyStatus {
    /// Every change was applied and confirmed.
    Complete,
    /// The apply stopped at the first rejected change.
    Partial,
}

/// The result of one scene apply.
#[derive(Clone, Debug)]
pub struct SceneApplyReport {
    pub status: ApplyStatus,
    /// Number of changed records before the failed address.
    pub applied: usize,
    /// The first address that did not apply.
    pub failed: Option<Key>,
    /// The records the apply changed.
    pub changed: Vec<Record>,
}

/// The device a server run opens.
pub enum Device {
    /// An in-memory UCX, for development and the parity tests.
    Mock(MockDevice),
    /// A Fireface on the kernel hwdep transport.
    #[cfg(feature = "alsa")]
    Fireface(totalcontrol_core::fireface::Fireface),
}

/// The Talkback generator configuration carried by device settings.
/// Shared by the server backend and the surface translators, so a
/// remote Talkback engage routes the configured source and dims.
pub fn talkback_config_from_settings(
    settings: &totalcontrol_core::DeviceSettings,
) -> TalkbackConfig {
    TalkbackConfig {
        source: settings.talk_channel,
        dim_db: settings.talkback_dim_db,
        listenback: settings.listen_channel,
        listenback_dim_db: settings.listenback_dim_db,
    }
}

impl Device {
    /// Open the device named on the command line.
    pub fn open(kind: &str) -> io::Result<Self> {
        Self::open_model(kind, None)
    }

    /// Open a Fireface of the requested model.
    ///
    /// `model` is `uc`, `ucx` or `auto`; the other kinds ignore it.  A unit
    /// that does not match is not opened, so a two-unit host serves the
    /// requested Fireface rather than the first one the kernel enumerates.
    pub fn open_model(kind: &str, model: Option<&str>) -> io::Result<Self> {
        match kind {
            "mock" => Self::open_mock(model),
            "ucx" => MockDevice::open_ucx()
                .map(Device::Mock)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string())),
            #[cfg(feature = "alsa")]
            "fireface" => {
                let wanted = match model.unwrap_or("auto") {
                    "auto" => None,
                    "uc" => Some(totalcontrol_core::fireface::Model::Uc),
                    "ucx" => Some(totalcontrol_core::fireface::Model::Ucx),
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("unknown Fireface model {other}"),
                        ))
                    }
                };
                totalcontrol_core::fireface::Fireface::open_model(wanted)
                    .map(Device::Fireface)
                    .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown device {other}"),
            )),
        }
    }

    fn open_mock(model: Option<&str>) -> io::Result<Device> {
        let device = match model.unwrap_or("ucx") {
            "ucx" => MockDevice::open_ucx(),
            "uc" => MockDevice::open_uc(),
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unknown mock model {other}"),
                ))
            }
        }
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;
        Ok(Device::Mock(device))
    }

    /// Open one unit by model and serial.  The serial selects the physical
    /// unit when two units share a model; an empty serial falls back to the
    /// first matching model.
    pub fn open_identity(
        kind: &str,
        model: Option<&str>,
        serial: Option<&str>,
    ) -> io::Result<Self> {
        let Some(serial) = serial.filter(|serial| !serial.is_empty()) else {
            return Self::open_model(kind, model);
        };
        match kind {
            "mock" => Self::open_mock(model),
            "ucx" => MockDevice::open_ucx()
                .map(Device::Mock)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string())),
            #[cfg(feature = "alsa")]
            "fireface" => {
                let model = match model.unwrap_or("auto") {
                    "uc" => totalcontrol_core::fireface::Model::Uc,
                    "ucx" => totalcontrol_core::fireface::Model::Ucx,
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("a serial needs a concrete Fireface model, not {other}"),
                        ))
                    }
                };
                totalcontrol_core::fireface::Fireface::open_identity(
                    &totalcontrol_core::fireface::DeviceIdentity {
                        model,
                        serial: serial.to_string(),
                    },
                )
                .map(Device::Fireface)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown device {other}"),
            )),
        }
    }

    /// The name TotalMix uses for the opened unit.
    pub fn default_name(&self) -> String {
        match self {
            Device::Mock(device) => {
                if device.is_ucx() {
                    "Fireface UCX (1)".to_string()
                } else {
                    "Fireface UC (1)".to_string()
                }
            }
            #[cfg(feature = "alsa")]
            Device::Fireface(device) => format!("{} (1)", device.info().name),
        }
    }

    /// The model behind the device.
    pub fn backend(self) -> Box<dyn Backend> {
        self.backend_with(Vec::new())
    }

    /// The model behind the device, with profile records added.
    pub fn backend_with(self, extra: Vec<Record>) -> Box<dyn Backend> {
        match self {
            Device::Mock(device) => Box::new(CoreBackend::new(device).with_extra(extra)),
            #[cfg(feature = "alsa")]
            Device::Fireface(device) => {
                Box::new(CoreBackend::new_with_seed_import(device, false).with_extra(extra))
            }
        }
    }

    /// The model this open device belongs to.
    pub fn model(&self) -> totalcontrol_core::fireface::device::Model {
        match self {
            Device::Mock(device) => {
                if device.is_ucx() {
                    totalcontrol_core::fireface::device::Model::Ucx
                } else {
                    totalcontrol_core::fireface::device::Model::Uc
                }
            }
            #[cfg(feature = "alsa")]
            Device::Fireface(device) => device.info().model,
        }
    }

    /// The file-safe identity of this unit, made from canonical model and
    /// serial.  The serial is omitted when the transport reports none.
    pub fn unit_key(&self) -> String {
        let (model, serial) = match self {
            Device::Mock(device) => (device.canonical_model(), device.serial_number()),
            #[cfg(feature = "alsa")]
            Device::Fireface(device) => (device.canonical_model(), device.serial_number()),
        };
        totalcontrol_core::workspace::unit_key(model, serial)
    }

    /// Request and collect the unit's pre-connect state, before any write.
    ///
    /// The UCX returns its requested full dump.  The UC has no full
    /// readback, so it returns `None` and the saved TCS-state is written.
    pub fn capture_pre_connect(
        &mut self,
    ) -> Result<Option<(HashMap<u16, u16>, bool)>, String> {
        match self {
            Device::Mock(_) => Ok(None),
            #[cfg(feature = "alsa")]
            Device::Fireface(device) => {
                if !device
                    .begin_connect_capture()
                    .map_err(|error| error.to_string())?
                {
                    return Ok(None);
                }
                let deadline = Instant::now() + Duration::from_secs(4);
                while device.connect_capture_pending() {
                    device.poll_events().map_err(|error| error.to_string())?;
                    if Instant::now() >= deadline {
                        return Err("the unit's pre-connect state dump timed out".into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let words = device.connect_capture_words();
                let complete =
                    words.len() > 1500 && words.contains_key(&0x3d46);
                Ok(Some((words, complete)))
            }
        }
    }
}


/// The zero-based slot of a layout store value (`1..6`).
fn store_layout_slot(value: f32) -> Option<usize> {
    let number = value.round() as i64;
    if (1..=6).contains(&number) {
        Some((number - 1) as usize)
    } else {
        None
    }
}

/// The zero-based slot of a layout recall value (`0..5`).
fn recall_layout_slot(value: f32) -> Option<usize> {
    let number = value.round() as i64;
    if (0..=5).contains(&number) {
        Some(number as usize)
    } else {
        None
    }
}

/// Remove hide-state and layout-mask fields from a snapshot payload
/// (a JSON document).  Snapshots carry mixer values only; the hide
/// fields are live host layout state (Remote spec §4.12.4).
fn strip_snapshot_hide(bytes: &[u8]) -> Option<Vec<u8>> {
    fn walk(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.remove("HideState");
                map.remove("Reserved1");
                for child in map.values_mut() {
                    walk(child);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item);
                }
            }
            _ => {}
        }
    }
    let mut document: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if let Some(mixer) = document.get_mut("mixer") {
        walk(mixer);
    }
    serde_json::to_vec(&document).ok()
}

/// The other lane of one channel's pair.
fn layout_pair_partner(
    id: crate::mixer_model::ChannelId,
) -> Option<crate::mixer_model::ChannelId> {
    if id.lane > 1 {
        return None;
    }
    Some(crate::mixer_model::ChannelId::new(
        id.family,
        id.port.0,
        id.lane ^ 1,
    ))
}

/// The number of one field value, or zero for a non-number.
fn value_number(field: &FieldValue) -> f32 {
    match field.value {
        Value::Number(number) => number,
        _ => 0.0,
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    /// The input boolean fields the authoritative model owns.
    const INPUT_BOOL_FIELDS: &'static [FieldId] = &[
        FieldId::Mute,
        FieldId::Phase,
        FieldId::Pfl,
        FieldId::Phantom,
        FieldId::Instrument,
        FieldId::AutoSet,
        FieldId::Pad,
        FieldId::Record,
        FieldId::MsCoding,
        FieldId::LowCutEnabled,
        FieldId::EqEnabled,
        FieldId::AutoLevelEnabled,
        FieldId::DynamicsEnabled,
    ];
    /// The playback boolean fields the authoritative model owns.
    const PLAYBACK_BOOL_FIELDS: &'static [FieldId] = &[
        FieldId::Phase,
        FieldId::Mute,
        FieldId::Record,
        FieldId::MsCoding,
    ];
    /// The output boolean fields the authoritative model owns.
    const OUTPUT_BOOL_FIELDS: &'static [FieldId] = &[
        FieldId::Phase,
        FieldId::Mute,
        FieldId::Record,
    ];
    /// The input numeric fields the authoritative model owns.
    const INPUT_NUMBER_FIELDS: &'static [FieldId] = &[
        FieldId::Width,
        FieldId::PreampGain,
        FieldId::ReferenceLevel,
        FieldId::FxSend,
        FieldId::LowCutSlope,
        FieldId::LowCutFreq,
        FieldId::EqBand1Freq,
        FieldId::EqBand1Q,
        FieldId::EqBand1Gain,
        FieldId::EqBand2Freq,
        FieldId::EqBand2Q,
        FieldId::EqBand2Gain,
        FieldId::EqBand3Freq,
        FieldId::EqBand3Q,
        FieldId::EqBand3Gain,
        FieldId::EqBand1Type,
        FieldId::EqBand3Type,
        FieldId::AutoMaxGain,
        FieldId::AutoHeadroom,
        FieldId::AutoRise,
        FieldId::CompGain,
        FieldId::CompAttack,
        FieldId::CompRelease,
        FieldId::CompThreshold,
        FieldId::CompRatio,
        FieldId::ExpThreshold,
        FieldId::ExpRatio,
    ];
    /// The input fields that live in the channel EQ state object.
    const INPUT_EQ_FIELDS: &'static [FieldId] = &[
        FieldId::LowCutEnabled,
        FieldId::EqEnabled,
        FieldId::LowCutSlope,
        FieldId::LowCutFreq,
        FieldId::EqBand1Freq,
        FieldId::EqBand1Q,
        FieldId::EqBand1Gain,
        FieldId::EqBand2Freq,
        FieldId::EqBand2Q,
        FieldId::EqBand2Gain,
        FieldId::EqBand3Freq,
        FieldId::EqBand3Q,
        FieldId::EqBand3Gain,
        FieldId::EqBand1Type,
        FieldId::EqBand3Type,
    ];
    /// The input fields that live in the channel dynamics state object.
    const INPUT_DYNAMICS_FIELDS: &'static [FieldId] = &[
        FieldId::AutoLevelEnabled,
        FieldId::DynamicsEnabled,
        FieldId::AutoMaxGain,
        FieldId::AutoHeadroom,
        FieldId::AutoRise,
        FieldId::CompGain,
        FieldId::CompAttack,
        FieldId::CompRelease,
        FieldId::CompThreshold,
        FieldId::CompRatio,
        FieldId::ExpThreshold,
        FieldId::ExpRatio,
    ];

    /// Wrap an open device.
    pub fn new(device: D) -> Self {
        Self::new_with_seed_import(device, true)
    }

    pub fn new_with_seed_import(device: D, seed_import_cells: bool) -> Self {
        let block5 = serialize::default_block5_slots(&device).into_iter().collect();
        let mut backend = Self {
            device: DeviceGate::new(device),
            state: MixerState::default(),
            retained: MixerState::default(),
            groups: crate::groups::Groups::default(),
            layouts: Default::default(),
            extra: Vec::new(),
            sequence: 1,
            generation: 0,
            seed_order: Vec::new(),
            ext_in: (false, None, 0.0),
            pfl_mode: false,
            pfl_exclusive: false,
            surround_51: false,
            surround_71: false,
            cells: std::collections::BTreeMap::new(),
            cell_undo: None,
            link_leaves: std::collections::BTreeMap::new(),
            host_fields: std::collections::BTreeMap::new(),
            name_buffers: std::collections::BTreeMap::new(),
            presets: std::collections::BTreeMap::new(),
            loading: false,
            suppress_delta: std::collections::BTreeSet::new(),
            last_state: None,
            device_state_known: false,
            seed_import_cells,
            block5,
            block5_pending: [0u8; 32],
            snapshots: vec![None; 8],
            snapshot_current: 0,
            action: None,
            batch_action: false,
            current_key: None,
            last_action_outcome: WriteOutcome::Acked,
            last_load_failure: None,
            law_violations: 0,
            law_violation_details: Vec::new(),
            typed_fallback_keys: Vec::new(),
            scene_apply: false,
            group_fanout: false,
            solo_group_fanout: false,
            present_signature: std::collections::BTreeSet::new(),
            undo_stack: std::collections::VecDeque::new(),
            redo_stack: Vec::new(),
            journal_gesture: None,
            journal_pending: None,
            journal_suppressed: false,
        };
        let profile = mixer_profile::for_device(backend.device.as_device());
        backend.present_signature =
            mixer_profile::present_channels(profile, backend.device.settings().sample_rate)
                .into_iter()
                .collect();
        backend.seed_cells();
        backend.seed_host_fields();
        backend.refresh_state();
        // CueToChannel defaults to Main Out.  A scene without a valid target
        // keeps this default, so Cue has a target from the first session.
        if backend.device.settings().cue_target.is_none() {
            backend.device.settings_mut().cue_target = Some(0);
            backend.refresh_cue_target(0);
        }
        backend
    }

    /// The served leaves of a channel that the typed device model does not
    /// own.  `None` for every field the typed model handles.
    fn host_only(block: u8, property: u16) -> Option<f32> {
        match (block, property) {
            (0, 0x0006 | 0x000c | 0x0012 | 0x0013 | 0x0030 | 0x0032) => Some(0.0),
            (1, 0x0006 | 0x000c | 0x000d | 0x0012 | 0x0013 | 0x0014 | 0x0030) => {
                Some(0.0)
            }
            (2, 0x0006 | 0x000c | 0x000d | 0x000e | 0x0012 | 0x0013 | 0x0030) => {
                Some(0.0)
            }
            _ => None,
        }
    }

    /// Rebuild the authoritative state from the device.
    ///
    /// This is the reconciliation step after a load, a full mixer write or a
    /// device reset.  A later action path refreshes only the affected fields.
    fn id_present(&self, id: &crate::mixer_model::ChannelId) -> bool {
        self.present_signature.is_empty() || self.present_signature.contains(id)
    }

    /// Rebuild the saved link leaves from the device's current pair links.
    ///
    /// A chosen device link must replace the saved leaf in the document, or
    /// the next load would replay the old link transition.
    pub(crate) fn refresh_link_leaves(&mut self) {
        self.link_leaves.clear();
        let families = [
            (0u8, self.device.inputs().len()),
            (1, self.device.playbacks().len()),
            (2, self.device.outputs().len()),
        ];
        for (block, count) in families {
            for channel in 0..count {
                let linked = match block {
                    0 => self.device.input_pair_linked(channel / 2),
                    1 => self.device.playback_linked(channel / 2),
                    2 => self.device.output_linked(channel / 2),
                    _ => false,
                };
                self.link_leaves.insert((block, channel as u8), linked);
            }
        }
    }

    pub(crate) fn refresh_state(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        self.state = mixer_projection::project(self.device.as_device(), profile);
        if !self.present_signature.is_empty() {
            let present = self.present_signature.clone();
            self.state.channels.retain(|id, _| present.contains(id));
            self.state.cells.retain(|(source, destination), _| {
                let Source::Channel(id) = source;
                if !present.contains(id) {
                    return false;
                }
                match destination {
                    Destination::Main => true,
                    Destination::Output(output) => present.contains(output),
                }
            });
        }
        self.device_state_known = true;
        self.apply_labels_to_model();
        self.sync_main_cells();
    }

    /// Move typed state for absent channels and dormant cells into the
    /// retained store.  The entered state is not served and not written.
    fn retain_absent(
        &mut self,
        present: &std::collections::BTreeSet<crate::mixer_model::ChannelId>,
    ) {
        let absent: Vec<_> = self
            .state
            .channels
            .keys()
            .filter(|id| !present.contains(*id))
            .copied()
            .collect();
        for id in absent {
            if let Some(channel) = self.state.channels.remove(&id) {
                self.retained.channels.insert(id, channel);
            }
        }
        let dormant: Vec<_> = self
            .state
            .cells
            .iter()
            .filter(|((source, destination), _)| {
                let Source::Channel(id) = source;
                if !present.contains(id) {
                    return true;
                }
                match destination {
                    Destination::Main => false,
                    Destination::Output(output) => !present.contains(output),
                }
            })
            .map(|(key, _)| *key)
            .collect();
        for key in dormant {
            if let Some(cell) = self.state.cells.remove(&key) {
                self.retained.cells.insert(key, cell);
            }
        }
    }

    /// Restore retained state for addresses that are present again.
    fn restore_retained(
        &mut self,
        present: &std::collections::BTreeSet<crate::mixer_model::ChannelId>,
    ) {
        let ready: Vec<_> = self
            .retained
            .channels
            .keys()
            .filter(|id| present.contains(*id))
            .copied()
            .collect();
        for id in ready {
            if let Some(channel) = self.retained.channels.remove(&id) {
                self.state.channels.entry(id).or_insert(channel);
            }
        }
        let ready_cells: Vec<_> = self
            .retained
            .cells
            .iter()
            .filter(|((source, destination), _)| {
                let Source::Channel(id) = source;
                if !present.contains(id) {
                    return false;
                }
                match destination {
                    Destination::Main => true,
                    Destination::Output(output) => present.contains(output),
                }
            })
            .map(|(key, _)| *key)
            .collect();
        for key in ready_cells {
            if let Some(cell) = self.retained.cells.remove(&key) {
                self.state.cells.entry(key).or_insert(cell);
            }
        }
    }

    /// Reconfigure the typed model to a present-channel set.
    ///
    /// The transition retains absent channels and dormant cells, restores
    /// retained state that is present again, and rebuilds the derived Main
    /// row.  The caller supplies the present set from the device
    /// configuration; the device topology is confirmed before this runs.
    /// Retain absent channels and destinations, restore the ones that return,
    /// and rebuild the derived Main row.
    pub fn reconfigure(&mut self, present: &[crate::mixer_model::ChannelId]) {
        let Some(order) =
            compiled_law_order(TransitionKind::Reconfigure, Direction::Any, LawContext::ANY)
        else {
            return;
        };
        let before = self.state.clone();
        let present: std::collections::BTreeSet<_> = present.iter().copied().collect();
        // Reconfigure is a model transition: it retains and restores state,
        // then rebuilds the Main derivation and the served mirror. It writes
        // no device value.
        for law in order {
            match law {
                LawId::ReconfigureRetain => self.retain_absent(&present),
                LawId::ReconfigureRestore => self.restore_retained(&present),
                LawId::MainScan => self.recompute_main_display(),
                LawId::MainMirror => self.sync_main_cells(),
                LawId::MainSend => {}
                other => {
                    log::warn!("Reconfigure row contains an unsupported law: {other:?}")
                }
            }
        }
        self.present_signature = present;
        self.finish_law_transition(TransitionKind::Reconfigure, &before);
    }

    /// Reconfigure when the configuration source reports a different present
    /// set.  Returns true when a reconfigure ran.
    pub fn note_configuration(
        &mut self,
        present: &[crate::mixer_model::ChannelId],
    ) -> bool {
        let next: std::collections::BTreeSet<_> = present.iter().copied().collect();
        if next == self.present_signature {
            return false;
        }
        self.reconfigure(present);
        true
    }

    /// Snapshot the typed host stores for the live-state document.
    fn host_document(&self) -> HostDocument {
        let cells = self
            .cells
            .iter()
            .filter(|(&(_, _, destination), _)| destination != 0)
            .map(|(&(block, source, destination), cell)| CellStoreDocument {
                block,
                source,
                destination,
                level: cell.level,
                pan: cell.pan,
                flags: cell.flags,
                materialised: cell.materialised,
            })
            .collect();
        let host_fields = self
            .host_fields
            .iter()
            .map(|(key, value)| {
                let property = key[0] as u16 | (key[1] as u16) << 8;
                let element = key[2] as u16 | (key[3] as u16) << 8;
                HostFieldDocument {
                    block: ((element >> 12) & 0x7) as u8,
                    channel: ((element >> 4) & 0xff) as u8,
                    property,
                    value: *value,
                }
            })
            .collect();
        // The link leaves are saved from the device, not the cache.  A link
        // changed in TotalMix must be in the next TCS-state even if the
        // server model has not polled it yet; otherwise the next restore
        // applies a stale split/join and can leave one side silent.
        let mut link_leaves = Vec::new();
        let families = [
            (0u8, self.device.inputs().len()),
            (1, self.device.playbacks().len()),
            (2, self.device.outputs().len()),
        ];
        for (block, count) in families {
            for channel in 0..count {
                let joined = match block {
                    0 => self.device.input_pair_linked(channel / 2),
                    1 => self.device.playback_linked(channel / 2),
                    2 => self.device.output_linked(channel / 2),
                    _ => false,
                };
                link_leaves.push(LinkLeafDocument {
                    block,
                    channel: channel as u8,
                    joined,
                });
            }
        }
        let block5 = self
            .block5
            .iter()
            .map(|(&(base, slot), bytes)| Block5Document {
                base,
                slot,
                bytes: *bytes,
            })
            .collect();
        let presets = self
            .presets
            .iter()
            .flat_map(|(&(family, slot), values)| {
                values.iter().map(move |(&property, &value)| PresetDocument {
                    family,
                    slot,
                    property,
                    value,
                })
            })
            .collect();
        let opaque = self
            .extra
            .iter()
            // The sample rate is live device state, not a saved record.
            .filter(|(key, _)| *key != serialize::block5_key(0x0004))
            .map(|(key, value)| RecordDocument {
                key: *key,
                value: *value,
            })
            .collect();
        let global_fader_members = self
            .groups
            .global_members()
            .iter()
            .map(|channel| crate::live_state::GroupMemberDocument {
                family: match channel.family {
                    Family::Input => 0,
                    Family::Playback => 1,
                    Family::Output => 2,
                },
                port: channel.port.0,
                lane: channel.lane,
            })
            .collect();
        HostDocument {
            cells,
            host_fields,
            link_leaves,
            block5,
            presets,
            opaque,
            runtime: RuntimeDocument {
                ext_in_on: self.ext_in.0,
                ext_in_source: self.ext_in.1.map(|source| source as u32),
                ext_in_gain: self.ext_in.2,
                pfl_mode: self.pfl_mode,
                pfl_exclusive: self.pfl_exclusive,
                surround_51: self.surround_51,
                surround_71: self.surround_71,
            },
            groups: self.groups.to_documents(),
            layouts: self
                .layouts
                .iter()
                .enumerate()
                .filter_map(|(slot, entry)| {
                    entry.as_ref().map(|members| {
                        crate::live_state::LayoutDocument {
                            slot: slot as u8,
                            members: members
                                .iter()
                                .map(|(id, hide)| crate::live_state::LayoutMemberDocument {
                                    family: match id.family {
                                        Family::Input => 0,
                                        Family::Playback => 1,
                                        Family::Output => 2,
                                    },
                                    port: id.port.0,
                                    lane: id.lane,
                                    hide: *hide,
                                })
                                .collect(),
                        }
                    })
                })
                .collect(),
            global_fader_members,
            global_fader_enabled: self.groups.global_enabled(),
            free_fader: self.groups.free_fader,
            sequence: self.sequence,
            retained: if self.retained.channels.is_empty() && self.retained.cells.is_empty() {
                None
            } else {
                Some(crate::live_state::encode_mixer(&self.retained))
            },
            snapshots: self
                .snapshots
                .iter()
                .map(|slot| slot.clone().unwrap_or_default())
                .collect(),
            snapshot_current: self.snapshot_current,
        }
    }

    /// The link records of the typed mixer, used before serialization so the
    /// device link state matches the saved state.
    fn mixer_link_records(
        &self,
        mixer: &MixerState,
        profile: &DeviceProfile,
    ) -> Vec<Record> {
        let mut records = Vec::new();
        let inputs = self.device.inputs().len();
        for pair in 0..(inputs + 1) / 2 {
            let Some(id) = mixer_projection::family_id(profile, Family::Input, pair * 2) else {
                continue;
            };
            push_link_records(&mut records, 0, pair, typed_link(mixer, id), inputs);
        }
        let playbacks = self.device.playbacks().len();
        for pair in 0..(playbacks + 1) / 2 {
            let Some(id) = mixer_projection::family_id(profile, Family::Playback, pair * 2) else {
                continue;
            };
            push_link_records(&mut records, 1, pair, typed_link(mixer, id), playbacks);
        }
        let outputs = self.device.outputs().len();
        let order = self.device.output_display_order();
        for pair in 0..(outputs + 1) / 2 {
            let display_pair = internal_to_display(&order, pair);
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, pair * 2) else {
                continue;
            };
            push_link_records(
                &mut records,
                2,
                display_pair,
                typed_link(mixer, id),
                outputs,
            );
        }
        records
    }

    /// Whether a hazard write is allowed for one field.
    ///
    /// A hazard field requires an explicit action, a known device state and a
    /// value that is not Unknown.  A non-hazard field is always allowed.
    fn hazard_write_allowed(
        &self,
        id: crate::mixer_model::ChannelId,
        field: FieldId,
    ) -> bool {
        if crate::mixer_model::hazard(field) == Hazard::None {
            return true;
        }
        if !self.device_state_known {
            return false;
        }
        self.state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&field))
            .map(|field| field.meta.sync != Sync::Unknown)
            .unwrap_or(false)
    }

    /// Read one model-owned input boolean from the device read-back.
    fn input_bool(&self, index: usize, field: FieldId) -> Option<bool> {
        let channel = self.device.inputs().get(index)?;
        match field {
            FieldId::Mute => Some(channel.mute),
            FieldId::Phase => Some(channel.phase),
            FieldId::Phantom => Some(channel.phantom),
            FieldId::Instrument => Some(channel.instrument),
            FieldId::AutoSet => Some(channel.autoset),
            FieldId::Pad => Some(channel.pad),
            FieldId::Record => Some(channel.record),
            FieldId::Pfl => Some(channel.pfl),
            FieldId::MsCoding => Some(channel.ms_proc),
            FieldId::LowCutEnabled => channel.eq.as_ref().map(|eq| eq.low_cut_enabled),
            FieldId::EqEnabled => channel.eq.as_ref().map(|eq| eq.enabled),
            FieldId::AutoLevelEnabled => {
                channel.dynamics.as_ref().map(|dynamics| dynamics.auto_level)
            }
            FieldId::DynamicsEnabled => channel.dynamics.as_ref().map(|dynamics| dynamics.on),
            _ => None,
        }
    }

    /// Set one model-owned input boolean through the Set row.
    fn set_input_bool(&mut self, index: usize, field_id: FieldId, on: bool) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Set, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        if !order.contains(&LawId::SetFieldStore) {
            return WriteOutcome::Rejected;
        }
        let before = self.state.clone();
        let mut outcome = WriteOutcome::Rejected;
        let mut stored = false;
        for law in order {
            match law {
                LawId::SoloPflExclusive => {
                    self.solo_pfl_exclusive_set_law(
                        ChannelId::Input(index),
                        field_id,
                        on,
                    );
                }
                LawId::SetFieldStore => {
                    outcome = self.set_input_bool_inner(index, field_id, on);
                    stored = outcome != WriteOutcome::Rejected;
                }
                LawId::SetLinkedMirror => {
                    if stored {
                        self.set_input_bool_mirror(index, field_id, on);
                    }
                }
                LawId::SetDerivedReconcile => {
                    if stored {
                        self.set_input_bool_derived(field_id);
                    }
                }
                LawId::SetPostcondition => {}
                other => log::warn!("Set row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Set, &before);
        outcome
    }

    /// `SetLinkedMirror` for an input boolean.  A linked pair carries one
    /// value for every field except Phase.  The addressed store already ran;
    /// this writes the partner through the same store body, not through the
    /// row, so the mirror cannot recurse.
    fn set_input_bool_mirror(&mut self, index: usize, field_id: FieldId, on: bool) {
        if field_id == FieldId::Phase || !self.device.input_pair_linked(index / 2) {
            return;
        }
        let partner = index ^ 1;
        if partner < self.device.inputs().len() {
            let outcome = self.set_input_bool_inner(partner, field_id, on);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "linked input {} {field_id:?} mirror did not confirm: {outcome:?}",
                    partner
                );
            }
        }
    }

    /// `SetDerivedReconcile` for an input boolean.  PFL flags the destination
    /// cells; other input booleans have no derived leaf.
    fn set_input_bool_derived(&mut self, field_id: FieldId) {
        if field_id == FieldId::Pfl {
            self.refresh_solo_cell_flags();
        }
    }

    /// Set one model-owned input boolean through the state and a write plan.
    ///
    /// The state moves to `Pending` before the device write.  A successful
    /// write and a matching read-back confirm it; any other outcome leaves the
    /// field `Divergent`, with the device value when one is readable.
    fn set_input_bool_inner(&mut self, index: usize, field_id: FieldId, on: bool) -> WriteOutcome {
        if field_id == FieldId::Pfl {
            return self.set_channel_pfl(ChannelId::Input(index), on);
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        // Record-arm is feature-gated: a unit without the record-arm feature
        // refuses record enables on every family (verified refused on the
        // UC, accepted on the UCX).
        // Disables proceed, as in the reference feature gate.
        if field_id == FieldId::Record && on && !profile.record_arm {
            return WriteOutcome::Rejected;
        }
        if Self::INPUT_EQ_FIELDS.contains(&field_id) && !self.input_has_eq(index) {
            return WriteOutcome::Rejected;
        }
        if Self::INPUT_DYNAMICS_FIELDS.contains(&field_id) && !self.input_has_dynamics(index) {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Input, field_id)
            .copied()
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        // M/S coding is stored per channel: the reference accepts it on a
        // split pair member as an ordinary per-channel write (verified on
        // the UC for both members of a split input pair).
        let Some(device_channel) = self.channel(0, index) else {
            return WriteOutcome::Rejected;
        };
        // A host-only field has no device register.  Write the device model
        // leaf the projection reads and confirm the model value.
        if matches!(row.write, crate::driver_map::DeviceWrite::HostOnly)
            && field_id == FieldId::Record
        {
            if let Some(channel) = self.device.inputs_mut().get_mut(index) {
                channel.record = on;
            } else {
                return WriteOutcome::Rejected;
            }
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    field_id,
                    FieldValue {
                        value: Value::Bool(on),
                        meta: ValueMeta::new(
                            Authority::Host,
                            Sync::Pending,
                            Storage::Primary,
                            Persistence::Snapshot,
                        ),
                    },
                );
            self.reconcile_channel_bool(id, field_id, on, WriteOutcome::Acked, Some(on));
            return WriteOutcome::Acked;
        }
        // A mute group adds a host override; the device holds the OR of the
        // individual value and the override.
        let expected = if field_id == FieldId::Mute {
            on || self.groups.mute_override(id)
        } else {
            on
        };
        // A write to the value the device already holds writes nothing.  The
        // read-back still confirms the model.
        if !self.loading && self.input_bool(index, field_id) == Some(expected) {
            self.reconcile_channel_bool_with(
                id,
                field_id,
                on,
                expected,
                WriteOutcome::Acked,
                Some(expected),
            );
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Bool(on),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::set_channel(
            Family::Input,
            field_id,
            device_channel,
            Value::Bool(expected),
            row,
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.input_bool(index, field_id);
        self.reconcile_channel_bool_with(id, field_id, on, expected, outcome, actual);
        outcome
    }

    /// Set one input or playback PFL through the shared monitoring action.
    /// PFL rewrites the cue target matrix and the source cells' solo flag; the
    /// field itself is host-visible state.  PFL and Solo are independent; the
    /// exclusive clear runs in the Set row before this action.
    fn set_channel_pfl(&mut self, channel: ChannelId, on: bool) -> WriteOutcome {
        let (family, index) = match channel {
            ChannelId::Input(index) => (Family::Input, index),
            ChannelId::Playback(index) => (Family::Playback, index),
            ChannelId::Output(_) => return WriteOutcome::Rejected,
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, family, index) else {
            return WriteOutcome::Rejected;
        };
        if self.channel_pfl(channel) == Some(on) {
            self.reconcile_channel_bool(id, FieldId::Pfl, on, WriteOutcome::Acked, Some(on));
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                FieldId::Pfl,
                FieldValue {
                    value: Value::Bool(on),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let outcome = match self.device.submit_now(WriteOp::Pfl { channel, on }) {
            Ok(()) => WriteOutcome::Acked,
            Err(error) => {
                log::warn!("{family:?} PFL {index} write failed: {error}");
                WriteOutcome::TimedOut
            }
        };
        let actual = self.channel_pfl(channel);
        self.reconcile_channel_bool(id, FieldId::Pfl, on, outcome, actual);
        outcome
    }

    /// Read one input or playback PFL leaf from the device model.
    fn channel_pfl(&self, channel: ChannelId) -> Option<bool> {
        match channel {
            ChannelId::Input(index) => self.device.inputs().get(index).map(|c| c.pfl),
            ChannelId::Playback(index) => {
                self.device.playbacks().get(index).map(|c| c.pfl)
            }
            ChannelId::Output(_) => None,
        }
    }

    /// The `SoloPflExclusive` law on the Set row.  An exclusive PFL leaves one
    /// PFL control active: every other input and playback PFL field is cleared
    /// before the addressed field is stored.  A linked pair is one control.
    fn solo_pfl_exclusive_set_law(
        &mut self,
        channel: ChannelId,
        field: FieldId,
        on: bool,
    ) {
        if field != FieldId::Pfl || !on || !self.pfl_exclusive || self.loading {
            return;
        }
        // Clear the device leaves without releasing the cue target, so the
        // new PFL rewrites the target once and the FX returns stay at
        // -65.0 dB across the handover.
        let _ = self.device.submit_now(WriteOp::ClearPflExcept(channel));
        let profile = mixer_profile::for_device(self.device.as_device());
        let keep = match channel {
            ChannelId::Input(index) | ChannelId::Playback(index) => Some(index),
            ChannelId::Output(_) => None,
        };
        let Some(keep) = keep else {
            return;
        };
        let keep_linked = match channel {
            ChannelId::Input(index) => self.device.input_pair_linked(index / 2),
            ChannelId::Playback(index) => self.device.playback_linked(index / 2),
            ChannelId::Output(_) => false,
        };
        for family in [Family::Input, Family::Playback] {
            let count = match family {
                Family::Input => self.device.inputs().len(),
                Family::Playback => self.device.playbacks().len(),
                Family::Output => 0,
            };
            for index in 0..count {
                let same = match channel {
                    ChannelId::Input(k) if family == Family::Input => k == index,
                    ChannelId::Playback(k) if family == Family::Playback => k == index,
                    _ => false,
                };
                if same {
                    continue;
                }
                let same_family = matches!(
                    (channel, family),
                    (ChannelId::Input(_), Family::Input)
                        | (ChannelId::Playback(_), Family::Playback)
                );
                if keep_linked && same_family && index / 2 == keep / 2 {
                    continue;
                }
                let Some(id) = mixer_projection::family_id(profile, family, index) else {
                    continue;
                };
                if let Some(field) = self
                    .state
                    .channels
                    .get_mut(&id)
                    .and_then(|channel| channel.fields.get_mut(&FieldId::Pfl))
                {
                    field.value = Value::Bool(false);
                    field.meta.sync = Sync::InSync;
                }
            }
        }
    }

    /// The `SoloPflExclusive` law on the Cell row.  Wire cell-flag writes
    /// never clear other sources' Solo bits, in either PFL Mode state
    /// (verified on the UC at the Main row and at hardware destinations):
    /// the exclusive clear lives in the host strip action, not in the
    /// cell setter.  This law therefore stores nothing.
    fn solo_pfl_exclusive_cell_law(
        &mut self,
        _source_block: u8,
        _source: usize,
        _dest: usize,
        _number: f32,
    ) {
    }

    /// Mirror the PFL and destination Solo scopes into the hardware
    /// destination cell flags.  The Main row is a derived display row; its
    /// flags are not a solo scope.
    fn refresh_solo_cell_flags(&mut self) {
        let outputs = self.device.outputs().len();
        for block in [
            serialize::BLOCK_SOURCE_INPUT,
            serialize::BLOCK_SOURCE_PLAYBACK,
        ] {
            let count = if block == serialize::BLOCK_SOURCE_INPUT {
                self.device.inputs().len()
            } else {
                self.device.playbacks().len()
            };
            for source in 0..count {
                let pfl = if block == serialize::BLOCK_SOURCE_INPUT {
                    self.device.inputs().get(source).map(|input| input.pfl)
                } else {
                    self.device.playbacks().get(source).map(|p| p.pfl)
                }
                .unwrap_or(false);
                let channel = if block == serialize::BLOCK_SOURCE_INPUT {
                    ChannelId::Input(source)
                } else {
                    ChannelId::Playback(source)
                };
                for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                    // PFL is a channel-wide scope and flags every
                    // destination.  Solo bits are stored per cell by the
                    // cell store; they are not derived from the device
                    // solo registry here (the registry is pair-scoped and
                    // would flag destinations the reference leaves clear).
                    let scope = self.pfl_mode && pfl;
                    let pfl_mode = self.pfl_mode;
                    let cell = self.cell_mut(block, source, dest);
                    let bits = cell.flags as i64;
                    // The stored cell flag leaf is authoritative outside
                    // PFL mode: the refresh may add a scoped bit but must
                    // not clear a stored one (a mirrored partner bit has
                    // no device-registry entry after a split).  In PFL
                    // mode the bit is derived from scope, so it clears
                    // with the scope.
                    cell.flags = if scope {
                        (bits | 0x40) as f32
                    } else if pfl_mode {
                        (bits & !0x40) as f32
                    } else {
                        bits as f32
                    };
                }
            }
        }
        self.reconcile_cells();
    }

    /// Reconcile one model-owned input boolean from the write outcome and
    /// read-back.
    ///
    /// An acknowledged write is `InSync` with the requested value; the
    /// poll reconcile remains the authority for genuine divergence.  A
    /// rejected or timed-out write stays `Divergent` even when the read-back
    /// happens to match, so a failed request is not reported as success.
    fn reconcile_channel_bool(
        &mut self,
        id: crate::mixer_model::ChannelId,
        field_id: FieldId,
        requested: bool,
        outcome: WriteOutcome,
        actual: Option<bool>,
    ) {
        self.reconcile_channel_bool_with(id, field_id, requested, requested, outcome, actual);
    }

    /// Confirm one channel boolean with the stored individual value separate
    /// from the value the device must hold.  A mute group adds an override, so
    /// the device can be muted while the served individual value stays 0.
    fn reconcile_channel_bool_with(
        &mut self,
        id: crate::mixer_model::ChannelId,
        field_id: FieldId,
        stored: bool,
        expected: bool,
        outcome: WriteOutcome,
        actual: Option<bool>,
    ) {
        let Some(field) = self
            .state
            .channels
            .get_mut(&id)
            .and_then(|channel| channel.fields.get_mut(&field_id))
        else {
            return;
        };
        match outcome {
            // An acknowledged write trusts the requested value. The
            // immediate read-back lagging the device cache is not a
            // divergence: substituting it served a stale value that the
            // next poll flipped back, oscillating the served leaf
            // around the true one. The poll reconcile stays the
            // authority for genuine divergence.
            WriteOutcome::Acked => {
                if actual.is_some_and(|value| value != expected) {
                    log::debug!(
                        "channel {field_id:?}: acked write, read-back {actual:?} still lagging"
                    );
                }
                field.value = Value::Bool(stored);
                field.meta.sync = Sync::InSync;
            }
            _ => {
                log::warn!(
                    "channel {field_id:?} did not confirm: {outcome:?}, read-back {actual:?}"
                );
                if let Some(actual) = actual {
                    field.value = Value::Bool(actual);
                    field.meta.sync = Sync::Divergent;
                } else {
                    field.meta.sync = Sync::Unverifiable;
                }
            }
        }
    }

    /// Confirm one boolean from the device read-back.  A mute group override
    /// keeps the stored individual value; the device holds the OR.
    fn reconcile_bool_from_device(
        &mut self,
        id: crate::mixer_model::ChannelId,
        field_id: FieldId,
        actual: bool,
    ) {
        let override_on = field_id == FieldId::Mute && self.groups.mute_override(id);
        let Some(field) = self
            .state
            .channels
            .get_mut(&id)
            .and_then(|channel| channel.fields.get_mut(&field_id))
        else {
            return;
        };
        if field.meta.sync == Sync::Pending {
            return;
        }
        if override_on {
            let stored = match field.value {
                Value::Bool(value) => value,
                _ => actual,
            };
            if actual == (stored || override_on) {
                field.meta.sync = Sync::InSync;
            } else {
                field.meta.sync = Sync::Divergent;
            }
        } else {
            field.value = Value::Bool(actual);
            field.meta.sync = Sync::InSync;
        }
    }

    /// Confirm the model's input booleans from the device read-back.
    ///
    /// A pending write is left to its action.  Any other value follows the
    /// device: the device is the authority for a device-backed field.
    fn reconcile_input_bools(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.inputs().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for &field_id in Self::INPUT_BOOL_FIELDS {
                let Some(actual) = self.input_bool(index, field_id) else {
                    continue;
                };
                self.reconcile_bool_from_device(id, field_id, actual);
            }
        }
    }

    /// Serve the authoritative input booleans when the model and device agree.
    ///
    /// The rest of the served state is still projected from the device.  A
    /// disagreement leaves the projected value in place until the next
    /// reconciliation, so a stale model never overrides the device.
    fn overlay_input_bools(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.inputs().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for &field_id in Self::INPUT_BOOL_FIELDS {
                let Some(property) =
                    crate::remote_map::channel_property(Family::Input, field_id)
                else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get(&id)
                    .and_then(|channel| channel.fields.get(&field_id))
                else {
                    continue;
                };
                if field.meta.sync != Sync::InSync {
                    continue;
                }
                let Value::Bool(on) = field.value else {
                    continue;
                };
                let override_on =
                    field_id == FieldId::Mute && self.groups.mute_override(id);
                if self.input_bool(index, field_id) != Some(on || override_on) {
                    continue;
                }
                // The hidden side of a linked pair serves only the mono
                // device fields; the rest of its strip belongs to no
                // displayed channel.
                if self.displayed_channel(0, index).is_none()
                    && !crate::reset_defaults::HIDDEN_FIELDS.contains(&property)
                {
                    continue;
                }
                let key = crate::state_map::channel_key(0, index as u8, property, 0);
                let value = f32_value(if on { 1.0 } else { 0.0 });
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// Serve the authoritative playback booleans.  A mute group keeps the
    /// served individual value even though the device carries the override.
    fn overlay_playback_bools(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.playbacks().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Playback, index) else {
                continue;
            };
            for &field_id in Self::PLAYBACK_BOOL_FIELDS {
                let Some(property) =
                    crate::remote_map::channel_property(Family::Playback, field_id)
                else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get(&id)
                    .and_then(|channel| channel.fields.get(&field_id))
                else {
                    continue;
                };
                if field.meta.sync != Sync::InSync {
                    continue;
                }
                let Value::Bool(on) = field.value else {
                    continue;
                };
                let override_on =
                    field_id == FieldId::Mute && self.groups.mute_override(id);
                if self.playback_bool(index, field_id) != Some(on || override_on) {
                    continue;
                }
                if self.displayed_channel(serialize::BLOCK_SOURCE_PLAYBACK, index).is_none()
                    && !crate::reset_defaults::HIDDEN_FIELDS.contains(&property)
                {
                    continue;
                }
                let key = crate::state_map::channel_key(
                    serialize::BLOCK_SOURCE_PLAYBACK,
                    index as u8,
                    property,
                    0,
                );
                let value = f32_value(if on { 1.0 } else { 0.0 });
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// Serve the authoritative output booleans, including the individual
    /// mute under a group override.
    fn overlay_output_bools(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let order = self.device.output_display_order();
        for index in 0..self.device.outputs().len() {
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
                continue;
            };
            for &field_id in Self::OUTPUT_BOOL_FIELDS {
                let Some(property) =
                    crate::remote_map::channel_property(Family::Output, field_id)
                else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get(&id)
                    .and_then(|channel| channel.fields.get(&field_id))
                else {
                    continue;
                };
                if field.meta.sync != Sync::InSync {
                    continue;
                }
                let Value::Bool(on) = field.value else {
                    continue;
                };
                let override_on =
                    field_id == FieldId::Mute && self.groups.mute_override(id);
                if self.output_bool(index, field_id) != Some(on || override_on) {
                    continue;
                }
                if self.displayed_channel(serialize::BLOCK_SOURCE_OUTPUT, index).is_none()
                    && !crate::reset_defaults::HIDDEN_FIELDS.contains(&property)
                {
                    continue;
                }
                let wire = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
                let key = crate::state_map::channel_key(
                    serialize::BLOCK_SOURCE_OUTPUT,
                    wire,
                    property,
                    0,
                );
                let value = f32_value(if on { 1.0 } else { 0.0 });
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// Read one model-owned playback boolean from the device read-back.
    fn playback_bool(&self, index: usize, field: FieldId) -> Option<bool> {
        let playback = self.device.playbacks().get(index)?;
        match field {
            FieldId::Phase => Some(playback.phase),
            FieldId::Mute => Some(playback.mute),
            FieldId::Record => Some(playback.record),
            FieldId::MsCoding => Some(playback.ms_proc),
            FieldId::Pfl => Some(playback.pfl),
            _ => None,
        }
    }

    /// Set one playback boolean through the Set row.
    fn set_playback_bool(
        &mut self,
        index: usize,
        field_id: FieldId,
        on: bool,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Set, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        if !order.contains(&LawId::SetFieldStore) {
            return WriteOutcome::Rejected;
        }
        let before = self.state.clone();
        let mut outcome = WriteOutcome::Rejected;
        let mut stored = false;
        for law in order {
            match law {
                LawId::SoloPflExclusive => {
                    self.solo_pfl_exclusive_set_law(
                        ChannelId::Playback(index),
                        field_id,
                        on,
                    );
                }
                LawId::SetFieldStore => {
                    outcome = self.set_playback_bool_inner(index, field_id, on);
                    stored = outcome != WriteOutcome::Rejected;
                }
                LawId::SetLinkedMirror => {
                    if stored {
                        self.set_playback_bool_mirror(index, field_id, on);
                    }
                }
                LawId::SetDerivedReconcile => {
                    if stored {
                        self.set_playback_bool_derived(field_id, outcome);
                    }
                }
                LawId::SetPostcondition => {}
                other => log::warn!("Set row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Set, &before);
        outcome
    }

    /// `SetLinkedMirror` for a playback boolean.  PFL is the pair-wide
    /// playback boolean; mute already carries its linked-pair target list.
    fn set_playback_bool_mirror(&mut self, index: usize, field_id: FieldId, on: bool) {
        // A linked playback pair carries one value for every boolean
        // except Phase, as on inputs: the mirror copies the written
        // member's strip leaf to the partner at write time.
        if field_id == FieldId::Phase || !self.device.playback_linked(index / 2) {
            return;
        }
        let partner = index ^ 1;
        if partner < self.device.playbacks().len() {
            let outcome = self.set_playback_bool_inner(partner, field_id, on);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "linked playback {} {field_id:?} mirror did not confirm: {outcome:?}",
                    partner
                );
            }
        }
    }

    /// `SetDerivedReconcile` for a playback boolean.  PFL refreshes the
    /// destination cells; a confirmed non-PFL boolean refreshes the matrix
    /// projection and the playback read-back.
    fn set_playback_bool_derived(&mut self, field_id: FieldId, outcome: WriteOutcome) {
        if field_id == FieldId::Pfl {
            self.refresh_solo_cell_flags();
        } else if outcome == WriteOutcome::Acked {
            // Width, M/S coding and FX send rewrite the device send
            // coefficients, but the stored cell leaves do not change:
            // the reference serves the same cells after such a write.
            // Rebuilding the cell store from the device projection would
            // drift the leaves, so only the strip read-back reconciles.
            self.reconcile_playback_bools();
        }
    }

    /// Set one playback boolean from the typed action.
    ///
    /// Playback phase has no device register: the value lives in the device
    /// model that the projection reads.  M/S is a send-matrix rewrite on a
    /// linked pair.
    fn set_playback_bool_inner(
        &mut self,
        index: usize,
        field_id: FieldId,
        on: bool,
    ) -> WriteOutcome {
        if field_id == FieldId::Pfl {
            return self.set_channel_pfl(ChannelId::Playback(index), on);
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, Family::Playback, index)
        else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        // Record-arm is feature-gated: a unit without the record-arm feature
        // refuses record enables on every family (verified refused on the
        // UC, accepted on the UCX).
        // Disables proceed, as in the reference feature gate.
        if field_id == FieldId::Record && on && !profile.record_arm {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Playback, field_id)
            .copied()
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        // M/S coding is stored per channel on playback pairs too (see the
        // input path); no pair-state gate applies.
        let expected = if field_id == FieldId::Mute {
            on || self.groups.mute_override(id)
        } else {
            on
        };
        // A linked playback pair mutes both sides; record is likewise
        // pair-wide while linked (the reference mirrors the leaf).
        let targets = if matches!(field_id, FieldId::Mute | FieldId::Record)
            && self.device.playback_linked(index / 2)
        {
            vec![index & !1, index | 1]
        } else {
            vec![index]
        };
        if targets
            .iter()
            .all(|&target| self.playback_bool(target, field_id) == Some(expected))
            && !self.loading
        {
            self.reconcile_channel_bool_with(
                id,
                field_id,
                on,
                expected,
                WriteOutcome::Acked,
                Some(expected),
            );
            return WriteOutcome::Acked;
        }
        if matches!(row.write, crate::driver_map::DeviceWrite::HostOnly)
            && matches!(field_id, FieldId::Phase | FieldId::Record)
        {
            // Pair-wide fields (record on a linked pair) store on every
            // target, device leaf and typed field alike.
            for &target in &targets {
                let Some(playback) = self.device.playbacks_mut().get_mut(target) else {
                    return WriteOutcome::Rejected;
                };
                match field_id {
                    FieldId::Phase => playback.phase = on,
                    FieldId::Record => playback.record = on,
                    _ => return WriteOutcome::Rejected,
                }
                let target_id =
                    mixer_projection::family_id(profile, Family::Playback, target)
                        .unwrap_or(id);
                self.state
                    .channels
                    .entry(target_id)
                    .or_default()
                    .fields
                    .insert(
                        field_id,
                        FieldValue {
                            value: Value::Bool(on),
                            meta: ValueMeta::new(
                                Authority::Host,
                                Sync::InSync,
                                Storage::Primary,
                                Persistence::Snapshot,
                            ),
                        },
                    );
            }
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Bool(on),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::from_ops(
            targets
                .iter()
                .map(|&target| WriteOp::Channel {
                    family: Family::Playback,
                    field: field_id,
                    channel: ChannelId::Playback(target),
                    value: Value::Bool(expected),
                    row,
                })
                .collect(),
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.playback_bool(index, field_id);
        self.reconcile_channel_bool_with(id, field_id, on, expected, outcome, actual);
        outcome
    }

    /// Read one model-owned playback numeric field from the device read-back.
    fn playback_number(&self, index: usize, field: FieldId) -> Option<f32> {
        let playback = self.device.playbacks().get(index)?;
        match field {
            FieldId::Width => Some(playback.width),
            FieldId::FxSend => Some(playback.fx_send_db),
            _ => None,
        }
    }

    /// Set one playback numeric field through the Set row.
    fn set_playback_number(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Set, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        if !order.contains(&LawId::SetFieldStore) {
            return WriteOutcome::Rejected;
        }
        let before = self.state.clone();
        let mut outcome = WriteOutcome::Rejected;
        let mut stored = false;
        for law in order {
            match law {
                LawId::SetFieldStore => {
                    outcome = self.set_playback_number_inner(index, field_id, requested);
                    stored = outcome != WriteOutcome::Rejected;
                }
                LawId::SetLinkedMirror => {
                    if stored {
                        self.set_playback_number_mirror(
                            index,
                            field_id,
                            requested,
                            outcome,
                        );
                    }
                }
                LawId::SetDerivedReconcile => {
                    // Width/M/S/FX-send writes change device coefficients
                    // only; the stored cell leaves stay (see the boolean
                    // derived law).
                }
                LawId::SetPostcondition | LawId::SoloPflExclusive => {}
                other => log::warn!("Set row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Set, &before);
        outcome
    }

    /// `SetLinkedMirror` for a playback number.
    ///
    /// A linked playback pair has one value for width and FX send.  Run the
    /// same store body for the partner so both leaves and both device blocks
    /// take the value.
    fn set_playback_number_mirror(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
        _outcome: WriteOutcome,
    ) {
        if !self.device.playback_linked(index / 2) {
            return;
        }
        if matches!(field_id, FieldId::Phase) {
            return;
        }
        let partner = index ^ 1;
        if partner >= self.device.playbacks().len() {
            return;
        }
        let partner_outcome = self.set_playback_number_inner(partner, field_id, requested);
        if partner_outcome != WriteOutcome::Acked {
            log::warn!(
                "linked playback {partner} {field_id:?} mirror did not confirm: {partner_outcome:?}"
            );
        }
    }

    /// Set one playback numeric field through the state and a write plan.
    fn set_playback_number_inner(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, Family::Playback, index)
        else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Playback, field_id)
            .copied()
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        // Width is stored per channel: the reference accepts it on a
        // split pair member (verified on the UC).
        let requested = match field_id {
            FieldId::Width => requested.clamp(-1.0, 1.0),
            FieldId::FxSend => {
                if requested <= -300.0 {
                    -300.0
                } else {
                    requested.clamp(-65.0, 0.0)
                }
            }
            _ => return WriteOutcome::Rejected,
        };
        if !self.loading && self.playback_number(index, field_id) == Some(requested) {
            self.reconcile_channel_number(
                id,
                field_id,
                requested,
                WriteOutcome::Acked,
                Some(requested),
            );
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Number(requested),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::set_channel(
            Family::Playback,
            field_id,
            ChannelId::Playback(index),
            Value::Number(requested),
            row,
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.playback_number(index, field_id);
        self.reconcile_channel_number(id, field_id, requested, outcome, actual);
        outcome
    }

    /// Confirm the model's playback booleans from the read-back.
    fn reconcile_playback_bools(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.playbacks().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Playback, index)
            else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for field_id in [FieldId::Phase, FieldId::Mute, FieldId::Record, FieldId::MsCoding] {
                let Some(actual) = self.playback_bool(index, field_id) else {
                    continue;
                };
                self.reconcile_bool_from_device(id, field_id, actual);
            }
        }
    }

    /// Confirm the model's playback numeric fields from the read-back.
    fn reconcile_playback_numbers(&mut self, force: bool) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.playbacks().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Playback, index)
            else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for field_id in [FieldId::Width, FieldId::FxSend] {
                let Some(actual) = self.playback_number(index, field_id) else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get_mut(&id)
                    .and_then(|channel| channel.fields.get_mut(&field_id))
                else {
                    continue;
                };
                if !force && field.meta.sync == Sync::Pending {
                    continue;
                }
                field.value = Value::Number(actual);
                field.meta.sync = Sync::InSync;
            }
        }
    }

    /// Read one model-owned output boolean from the device read-back.
    fn output_bool(&self, index: usize, field: FieldId) -> Option<bool> {
        let output = self.device.outputs().get(index)?;
        match field {
            FieldId::Phase => Some(if index % 2 == 0 {
                output.phase_l
            } else {
                output.phase_r
            }),
            FieldId::Mute => Some(output.mute),
            FieldId::Record => Some(output.record),
            _ => None,
        }
    }

    /// Set one model-owned output boolean through the Output row.
    fn set_output_bool(
        &mut self,
        index: usize,
        field_id: FieldId,
        on: bool,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Output, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        let before = self.state.clone();
        let mut outcome = None;
        for law in order {
            if law == LawId::OutputStripLeaf {
                outcome = Some(self.output_strip_leaf_bool_law(index, field_id, on));
            }
        }
        let outcome = outcome.unwrap_or(WriteOutcome::Rejected);
        self.finish_law_transition(TransitionKind::Output, &before);
        outcome
    }

    fn output_strip_leaf_bool_law(
        &mut self,
        index: usize,
        field_id: FieldId,
        on: bool,
    ) -> WriteOutcome {
        self.apply_output_bool(index, field_id, on)
    }

    /// Set one model-owned output boolean through the state and a write plan.
    fn apply_output_bool(
        &mut self,
        index: usize,
        field_id: FieldId,
        on: bool,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        // Record-arm is feature-gated: a unit without the record-arm feature
        // refuses record enables on every family (verified refused on the
        // UC, accepted on the UCX).
        // Disables proceed, as in the reference feature gate.
        if field_id == FieldId::Record && on && !profile.record_arm {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Output, field_id)
            .copied()
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        let expected = if field_id == FieldId::Mute {
            on || self.groups.mute_override(id)
        } else {
            on
        };
        // A linked output pair has one mute, record or PFL leaf: the
        // action writes both sides.
        let targets = if matches!(field_id, FieldId::Mute | FieldId::Record | FieldId::Pfl)
            && self.device.output_linked(index / 2)
        {
            vec![index & !1, index | 1]
        } else {
            vec![index]
        };
        // A write to the value the device already holds writes nothing.  The
        // read-back still confirms the model.
        if targets
            .iter()
            .all(|&target| self.output_bool(target, field_id) == Some(expected))
            && !self.loading
        {
            self.reconcile_channel_bool_with(
                id,
                field_id,
                on,
                expected,
                WriteOutcome::Acked,
                Some(expected),
            );
            return WriteOutcome::Acked;
        }
        if matches!(row.write, crate::driver_map::DeviceWrite::HostOnly) {
            if !matches!(field_id, FieldId::Record | FieldId::Pfl) {
                return WriteOutcome::Rejected;
            }
            for &target in &targets {
                if let Some(output) = self.device.outputs_mut().get_mut(target) {
                    match field_id {
                        FieldId::Record => output.record = on,
                        FieldId::Pfl => output.pfl = on,
                        _ => {}
                    }
                }
            }
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    field_id,
                    FieldValue {
                        value: Value::Bool(on),
                        meta: ValueMeta::new(
                            Authority::Host,
                            Sync::InSync,
                            Storage::Primary,
                            Persistence::Snapshot,
                        ),
                    },
                );
            self.reconcile_output_bools();
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Bool(on),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::from_ops(
            targets
                .iter()
                .map(|&target| WriteOp::Channel {
                    family: Family::Output,
                    field: field_id,
                    channel: ChannelId::Output(target),
                    value: Value::Bool(expected),
                    row,
                })
                .collect(),
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.output_bool(index, field_id);
        self.reconcile_channel_bool_with(id, field_id, on, expected, outcome, actual);
        // The partner of a linked pair follows the same device value.
        self.reconcile_output_bools();
        outcome
    }

    /// Confirm the model's output booleans from the device read-back.
    fn reconcile_output_bools(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.outputs().len() {
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index)
            else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for field_id in [FieldId::Phase, FieldId::Mute, FieldId::Record] {
                let Some(actual) = self.output_bool(index, field_id) else {
                    continue;
                };
                self.reconcile_bool_from_device(id, field_id, actual);
            }
        }
    }

    /// Set one output cue through the Monitor row.
    fn set_output_cue(&mut self, index: usize, on: bool) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Monitor, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        if !order.contains(&LawId::MonitorCueTarget) {
            return WriteOutcome::Rejected;
        }
        let before = self.state.clone();
        let outcome = self.set_output_cue_inner(index, on);
        self.finish_law_transition(TransitionKind::Monitor, &before);
        outcome
    }

    /// Run the shared Cue action for one output channel.
    ///
    /// Cue copies the output's submix into the Cue/PFL target and restores it
    /// on release.  The device owns the matrix transition; the served cue flag
    /// and the block-3 cue channel are host state.  A linked pair carries one
    /// cue on both sides; a split pair carries it on the selected side.
    fn set_output_cue_inner(&mut self, index: usize, on: bool) -> WriteOutcome {
        let pair = index / 2;
        if self.device
            .submit_now(WriteOp::Cue { channel: index, on })
            .is_err()
        {
            return WriteOutcome::TimedOut;
        }
        let active = self.device.cue();
        // Cueing the target itself forces CueChannel to -1 (TMFX
        // model_setter 0x0018 guard): the device released the previous
        // cue and engaged nothing.  Publish that state; do not reject,
        // or the served flags keep showing the released cue.
        let cued = active == Some(index);
        let profile = mixer_profile::for_device(self.device.as_device());
        for output in self.device.outputs_mut() {
            output.pfl = false;
        }
        let linked = self.device.output_linked(pair);
        let flagged: Vec<usize> = if linked {
            vec![pair * 2, pair * 2 + 1]
        } else {
            vec![index]
        };
        for channel in flagged {
            if let Some(output) = self.device.outputs_mut().get_mut(channel) {
                output.pfl = cued;
            }
            if let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, channel) {
                self.state.channels.entry(id).or_default().fields.insert(
                    FieldId::Pfl,
                    FieldValue {
                        value: Value::Bool(cued),
                        meta: ValueMeta::new(
                            Authority::Host,
                            Sync::InSync,
                            Storage::Primary,
                            Persistence::Snapshot,
                        ),
                    },
                );
            }
        }
        let active = active.map(|channel| channel as f32).unwrap_or(-1.0);
        self.state.monitor.global.fields.insert(
            FieldId::CueChannel,
            FieldValue {
                value: Value::Number(active),
                meta: ValueMeta::new(
                    Authority::Host,
                    Sync::Reported,
                    Storage::Primary,
                    Persistence::Device,
                ),
            },
        );
        WriteOutcome::Acked
    }

    /// Read one model-owned output numeric field from the device read-back.
    fn output_number(&self, index: usize, field: FieldId) -> Option<f32> {
        let output = self.device.outputs().get(index)?;
        match field {
            FieldId::FxReturn => Some(output.fx_return_db),
            FieldId::ReferenceLevel => Some(output.ref_level as f32),
            FieldId::OutputFaderLevel => Some(serialize::linear_to_db(output.volume)),
            FieldId::OutputFaderBalance => Some(output.balance as f32 / 100.0),
            FieldId::TalkbackSelect => Some(output.talkback_select as f32),
            _ => None,
        }
    }

    /// Set one model-owned output numeric field through the Output row.
    fn set_output_number(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Output, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        let before = self.state.clone();
        let mut outcome = None;
        for law in order {
            outcome = match law {
                LawId::OutputFaderColumn
                    if matches!(
                        field_id,
                        FieldId::OutputFaderLevel | FieldId::OutputFaderBalance
                    ) =>
                {
                    Some(self.output_fader_column_law(index, field_id, requested))
                }
                LawId::OutputStripLeaf
                    if matches!(field_id, FieldId::FxReturn | FieldId::TalkbackSelect) =>
                {
                    Some(self.output_strip_leaf_law(index, field_id, requested))
                }
                LawId::OutputReference if field_id == FieldId::ReferenceLevel => {
                    Some(self.output_reference_law(index, field_id, requested))
                }
                _ => continue,
            };
        }
        let outcome = outcome.unwrap_or(WriteOutcome::Rejected);
        self.finish_law_transition(TransitionKind::Output, &before);
        outcome
    }

    fn output_fader_column_law(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        self.apply_output_number(index, field_id, requested)
    }

    fn output_strip_leaf_law(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        self.apply_output_number(index, field_id, requested)
    }

    fn output_reference_law(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        if field_id != FieldId::ReferenceLevel {
            return self.apply_output_number(index, field_id, requested);
        }
        if index >= 8 {
            return self.apply_output_number(index, field_id, requested);
        }
        let code = requested.round().clamp(0.0, 4.0) as u16;
        self.apply_reference_group(Family::Output, index, code)
    }

    /// The shared output numeric body. Each Output law selects the field it
    /// owns before this runs.
    fn apply_output_number(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Output, field_id)
            .copied()
            .or_else(|| crate::driver_map::other_row(profile, Family::Output, field_id))
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        let requested = match field_id {
            FieldId::FxReturn => requested.clamp(-65.0, 0.0),
            FieldId::OutputFaderLevel => requested.clamp(-65.0, 6.0),
            FieldId::OutputFaderBalance => requested.clamp(-1.0, 1.0),
            FieldId::TalkbackSelect => requested.round().clamp(-1.0, 127.0),
            _ => requested,
        };
        let fader_old = if field_id == FieldId::OutputFaderLevel {
            self.output_number(index, field_id)
        } else {
            None
        };
        // The output FX return, fader balance and talkback select are
        // pair-wide on a linked pair.  The action writes both sides, so a
        // backend whose setter does not mirror still matches the served leaf.
        let targets = if matches!(
            field_id,
            FieldId::FxReturn | FieldId::OutputFaderBalance | FieldId::TalkbackSelect
        ) && self.device.output_linked(index / 2)
        {
            vec![index & !1, index | 1]
        } else {
            vec![index]
        };
        if targets
            .iter()
            .all(|&target| self.output_number(target, field_id) == Some(requested))
            && !self.loading
        {
            self.reconcile_channel_number(
                id,
                field_id,
                requested,
                WriteOutcome::Acked,
                Some(requested),
            );
            return WriteOutcome::Acked;
        }
        if matches!(row.write, crate::driver_map::DeviceWrite::HostOnly) {
            if field_id != FieldId::TalkbackSelect {
                return WriteOutcome::Rejected;
            }
            for &target in &targets {
                if let Some(output) = self.device.outputs_mut().get_mut(target) {
                    output.talkback_select = requested as i8;
                }
            }
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    field_id,
                    FieldValue {
                        value: Value::Number(requested),
                        meta: ValueMeta::new(
                            Authority::Host,
                            Sync::InSync,
                            Storage::Primary,
                            Persistence::Snapshot,
                        ),
                    },
                );
            self.reconcile_output_numbers(false);
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Number(requested),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::from_ops(
            targets
                .iter()
                .map(|&target| WriteOp::Channel {
                    family: Family::Output,
                    field: field_id,
                    channel: ChannelId::Output(target),
                    value: Value::Number(requested),
                    row,
                })
                .collect(),
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.output_number(index, field_id);
        self.reconcile_channel_number(id, field_id, requested, outcome, actual);
        // The partner of a linked pair follows the same device value.
        self.reconcile_output_numbers(false);
        if outcome == WriteOutcome::Acked && field_id == FieldId::OutputFaderLevel {
            if let Some(old) = fader_old {
                self.group_fader_law(
                    Family::Output,
                    serialize::BLOCK_SOURCE_OUTPUT,
                    index,
                    0,
                    requested - old,
                    old,
                );
            }
        }
        outcome
    }

    /// Set one monitor path level through the assigned output pair's fader.
    pub fn set_monitor_level(
        &mut self,
        path: crate::mixer_model::PathId,
        db: f32,
    ) -> WriteOutcome {
        let Some(pair) = self.monitor_pair_for_path(path) else {
            return WriteOutcome::Rejected;
        };
        let mut outcome = WriteOutcome::Acked;
        for side in 0..2 {
            let result = self.set_output_number(
                pair * 2 + side,
                FieldId::OutputFaderLevel,
                db,
            );
            if result != WriteOutcome::Acked {
                outcome = result;
            }
        }
        self.state.monitor.paths.entry(path).or_default().fields.insert(
            FieldId::MonitorLevel,
            FieldValue {
                value: Value::Number(db),
                meta: ValueMeta::new(
                    Authority::Device,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
        outcome
    }

    /// Set one monitor path mute through the assigned output pair's mute.
    pub fn set_monitor_mute(
        &mut self,
        path: crate::mixer_model::PathId,
        on: bool,
    ) -> WriteOutcome {
        let Some(pair) = self.monitor_pair_for_path(path) else {
            return WriteOutcome::Rejected;
        };
        let mut outcome = WriteOutcome::Acked;
        for side in 0..2 {
            let result = self.set_output_bool(pair * 2 + side, FieldId::Mute, on);
            if result != WriteOutcome::Acked {
                outcome = result;
            }
        }
        let actual = self
            .output_bool(pair * 2, FieldId::Mute)
            .unwrap_or(on);
        self.state.monitor.paths.entry(path).or_default().fields.insert(
            FieldId::MonitorMute,
            FieldValue {
                value: Value::Bool(actual),
                meta: ValueMeta::new(
                    Authority::Device,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
        outcome
    }

    /// Rebuild the working matrix from the device projection.
    ///
    /// A setter that rewrites sends (width, M/S, FX send) changes cells the
    /// action did not address.  The projection is the device ground truth;
    /// replacing the working leaves keeps the served matrix honest.
    fn reconcile_output_numbers(&mut self, force: bool) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.outputs().len() {
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index)
            else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for field_id in [
                FieldId::FxReturn,
                FieldId::ReferenceLevel,
                FieldId::OutputFaderLevel,
                FieldId::OutputFaderBalance,
                FieldId::TalkbackSelect,
            ] {
                // On the UC the output property-0x0004 leaf is the raw
                // Chan Level strip value, host-stored; the device
                // reference code must not overwrite it.
                if profile.model == "Fireface UC" && field_id == FieldId::ReferenceLevel {
                    continue;
                }
                let Some(actual) = self.output_number(index, field_id) else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get_mut(&id)
                    .and_then(|channel| channel.fields.get_mut(&field_id))
                else {
                    continue;
                };
                if !force && field.meta.sync == Sync::Pending {
                    continue;
                }
                field.value = Value::Number(actual);
                field.meta.sync = Sync::InSync;
            }
        }
    }

    /// Read one model-owned input numeric field from the device read-back.
    fn input_number(&self, index: usize, field: FieldId) -> Option<f32> {
        let channel = self.device.inputs().get(index)?;
        match field {
            FieldId::Width => Some(channel.width),
            FieldId::PreampGain => Some(
                channel
                    .gain
                    .map(|gain| gain as f32)
                    .unwrap_or(channel.gain_value),
            ),
            FieldId::ReferenceLevel => Some(
                channel
                    .level
                    .map(|level| level.code() as f32)
                    .unwrap_or(channel.ref_level as f32),
            ),
            FieldId::FxSend => Some(channel.fx_send_db),
            FieldId::LowCutSlope
            | FieldId::LowCutFreq
            | FieldId::EqBand1Freq
            | FieldId::EqBand1Q
            | FieldId::EqBand1Gain
            | FieldId::EqBand2Freq
            | FieldId::EqBand2Q
            | FieldId::EqBand2Gain
            | FieldId::EqBand3Freq
            | FieldId::EqBand3Q
            | FieldId::EqBand3Gain
            | FieldId::EqBand1Type
            | FieldId::EqBand3Type => {
                let property = crate::remote_map::channel_property(Family::Input, field)?;
                reset_defaults::read_input(channel, property)
            }
            FieldId::AutoMaxGain
            | FieldId::AutoHeadroom
            | FieldId::AutoRise
            | FieldId::CompGain
            | FieldId::CompAttack
            | FieldId::CompRelease
            | FieldId::CompThreshold
            | FieldId::CompRatio
            | FieldId::ExpThreshold
            | FieldId::ExpRatio => {
                let property = crate::remote_map::channel_property(Family::Input, field)?;
                reset_defaults::read_input(channel, property)
            }
            _ => None,
        }
    }

    /// The safe input-gain range of one channel, in device steps.
    ///
    /// Gain is a physical hazard.  The profile range is the bound the action
    /// clamps to before any device write.
    fn input_gain_range(&self, index: usize) -> Option<(f32, f32)> {
        let profile = mixer_profile::for_device(self.device.as_device());
        let preamp = profile.preamps.iter().find(|preamp| preamp.input == index)?;
        if preamp.gain_step <= 0.0 || preamp.gain_max <= preamp.gain_min {
            return None;
        }
        let steps = ((preamp.gain_max - preamp.gain_min) / preamp.gain_step).round();
        Some((0.0, steps))
    }

    /// Whether one input has a selectable reference level in the profile.
    fn input_has_level(&self, index: usize) -> bool {
        let profile = mixer_profile::for_device(self.device.as_device());
        profile
            .preamps
            .iter()
            .any(|preamp| preamp.input == index && preamp.level)
    }

    /// Whether one input has an EQ state object.
    fn input_has_eq(&self, index: usize) -> bool {
        self.device
            .inputs()
            .get(index)
            .map_or(false, |channel| channel.eq.is_some())
    }

    /// Whether one input has a dynamics state object.
    fn input_has_dynamics(&self, index: usize) -> bool {
        self.device
            .inputs()
            .get(index)
            .map_or(false, |channel| channel.dynamics.is_some())
    }

    /// Clamp one numeric dynamics field to the device range.
    fn clamp_dynamics_number(&self, field: FieldId, requested: f32) -> Option<f32> {
        Some(match field {
            FieldId::AutoMaxGain => requested.clamp(0.0, 18.0),
            FieldId::AutoHeadroom => requested.clamp(3.0, 12.0),
            FieldId::AutoRise => requested.clamp(0.1, 9.9),
            FieldId::CompGain => requested.clamp(-30.0, 30.0),
            FieldId::CompAttack => requested.round().clamp(0.0, 200.0),
            FieldId::CompRelease => requested.round().clamp(100.0, 999.0),
            FieldId::CompThreshold => requested.clamp(-60.0, 0.0),
            FieldId::CompRatio => requested.clamp(1.0, 10.0),
            FieldId::ExpThreshold => requested.clamp(-99.0, -20.0),
            FieldId::ExpRatio => requested.clamp(1.0, 10.0),
            _ => return None,
        })
    }

    /// Clamp one numeric EQ field to the device range.
    fn clamp_eq_number(&self, field: FieldId, requested: f32) -> Option<f32> {
        Some(match field {
            FieldId::LowCutSlope => requested.round().clamp(0.0, 3.0),
            FieldId::LowCutFreq => requested.round().clamp(20.0, 500.0),
            FieldId::EqBand1Freq | FieldId::EqBand2Freq | FieldId::EqBand3Freq => {
                requested.round().clamp(20.0, 20_000.0)
            }
            FieldId::EqBand1Q | FieldId::EqBand2Q | FieldId::EqBand3Q => {
                requested.clamp(0.7, 5.0)
            }
            FieldId::EqBand1Gain | FieldId::EqBand2Gain | FieldId::EqBand3Gain => {
                requested.clamp(-20.0, 20.0)
            }
            FieldId::EqBand1Type | FieldId::EqBand3Type => requested.round().clamp(0.0, 3.0),
            _ => return None,
        })
    }

    /// Set one model-owned input numeric field through the Set row.
    fn set_input_number(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Set, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        if !order.contains(&LawId::SetFieldStore) {
            return WriteOutcome::Rejected;
        }
        let before = self.state.clone();
        let mut outcome = WriteOutcome::Rejected;
        let mut stored = false;
        for law in order {
            match law {
                LawId::SetFieldStore => {
                    outcome = self.set_input_number_inner(index, field_id, requested);
                    stored = outcome != WriteOutcome::Rejected;
                }
                LawId::SetLinkedMirror => {
                    if stored {
                        self.set_input_number_mirror(index, field_id, requested, outcome);
                    }
                }
                LawId::SetDerivedReconcile | LawId::SetPostcondition => {}
                LawId::SoloPflExclusive => {}
                other => log::warn!("Set row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Set, &before);
        outcome
    }

    /// `SetLinkedMirror` for an input number.
    ///
    /// A linked pair has one value for every pair-wide field: the RME link
    /// law mirrors every strip field except phase and preamp gain.  Run the
    /// same store body for the partner so both model leaves and both device
    /// channel blocks take the value.  Width already writes both sides in the
    /// device setter; the partner body then only reconciles its leaf.
    fn set_input_number_mirror(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
        _outcome: WriteOutcome,
    ) {
        if !self.device.input_pair_linked(index / 2) {
            return;
        }
        if matches!(field_id, FieldId::Phase | FieldId::PreampGain) {
            return;
        }
        // Inputs 5-8 share one reference code.  The group body already wrote
        // all four leaves and the shared device register.
        if field_id == FieldId::ReferenceLevel && (4..8).contains(&index) {
            return;
        }
        let partner = index ^ 1;
        if partner >= self.device.inputs().len() {
            return;
        }
        let partner_outcome = self.set_input_number_inner(partner, field_id, requested);
        if partner_outcome != WriteOutcome::Acked {
            log::warn!(
                "linked input {partner} {field_id:?} mirror did not confirm: {partner_outcome:?}"
            );
        }
    }

    /// Set one model-owned input numeric field through the state and a write
    /// plan.
    fn set_input_number_inner(
        &mut self,
        index: usize,
        field_id: FieldId,
        requested: f32,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
            return WriteOutcome::Rejected;
        };
        if !self.hazard_write_allowed(id, field_id) {
            return WriteOutcome::Rejected;
        }
        if Self::INPUT_EQ_FIELDS.contains(&field_id) && !self.input_has_eq(index) {
            return WriteOutcome::Rejected;
        }
        if Self::INPUT_DYNAMICS_FIELDS.contains(&field_id) && !self.input_has_dynamics(index) {
            return WriteOutcome::Rejected;
        }
        let Some(row) = crate::driver_map::for_profile(profile)
            .row(Family::Input, field_id)
            .copied()
        else {
            return WriteOutcome::Rejected;
        };
        if matches!(
            row.write,
            crate::driver_map::DeviceWrite::Unsupported | crate::driver_map::DeviceWrite::Open
        ) {
            return WriteOutcome::Rejected;
        }
        // Width is stored per channel; a split pair member accepts it
        // (verified on the UC, as for M/S coding).
        // The reference level is one group above input 2 on the UCX.  The
        // group transition writes the code to every member and the shared
        // device register; the addressed channel is not a separate
        // control.  On the UC the reference level is per channel with
        // codes 0..=4 (verified against TotalMix FX).
        if field_id == FieldId::ReferenceLevel {
            let grouped =
                profile.model == "Fireface UCX" && (4..8).contains(&index);
            if grouped {
                let code = requested.round().clamp(0.0, 4.0) as u16;
                return self.apply_reference_group(Family::Input, index, code);
            }
        }
        let Some(device_channel) = self.channel(0, index) else {
            return WriteOutcome::Rejected;
        };
        let requested = match field_id {
            FieldId::Width => requested.clamp(-1.0, 1.0),
            // Gain is a physical hazard.  Round to the device step and clamp
            // to the profile range before the write.
            FieldId::PreampGain => {
                let Some((_, max)) = self.input_gain_range(index) else {
                    return WriteOutcome::Rejected;
                };
                requested.round().clamp(0.0, max)
            }
            FieldId::ReferenceLevel => {
                let code = requested.round();
                let max = if profile.model == "Fireface UC" {
                    4.0
                } else {
                    2.0
                };
                if !(0.0..=max).contains(&code) {
                    return WriteOutcome::Rejected;
                }
                code
            }
            FieldId::FxSend => {
                // The wire off value is the -300 dB sentinel; the knob range
                // is -65..0 dB.  Keep the sentinel so a saved off send
                // restores as off instead of the minimum send.
                if requested <= -300.0 {
                    -300.0
                } else {
                    requested.clamp(-65.0, 0.0)
                }
            }
            _ => self
                .clamp_eq_number(field_id, requested)
                .or_else(|| self.clamp_dynamics_number(field_id, requested))
                .unwrap_or(requested),
        };
        if !self.loading && self.input_number(index, field_id) == Some(requested) {
            self.reconcile_channel_number(
                id,
                field_id,
                requested,
                WriteOutcome::Acked,
                Some(requested),
            );
            return WriteOutcome::Acked;
        }
        // The host keeps the reference-level leaf on every input when the
        // unit has software reference levels.  Only a channel with a
        // physical level switch reaches the device; the rest store the model
        // value and serve it.  A unit whose levels are hardware-only keeps
        // the leaf refused.
        // The UC carries a reference-level switch on every input, so its
        // writes always take the device path.
        if field_id == FieldId::ReferenceLevel
            && profile.model != "Fireface UC"
            && !self.input_has_level(index)
        {
            let unit_has_software_level = mixer_profile::for_device(self.device.as_device())
                .preamps
                .iter()
                .any(|preamp| preamp.level);
            if !unit_has_software_level {
                return WriteOutcome::Rejected;
            }
            if let Some(channel) = self.device.inputs_mut().get_mut(index) {
                channel.ref_level = requested as u16;
            }
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    field_id,
                    FieldValue {
                        value: Value::Number(requested),
                        meta: ValueMeta::new(
                            Authority::Host,
                            Sync::InSync,
                            Storage::Primary,
                            Persistence::Snapshot,
                        ),
                    },
                );
            return WriteOutcome::Acked;
        }
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                field_id,
                FieldValue {
                    value: Value::Number(requested),
                    meta: ValueMeta::new(
                        Authority::Device,
                        Sync::Pending,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        let plan = WritePlan::set_channel(
            Family::Input,
            field_id,
            device_channel,
            Value::Number(requested),
            row,
        );
        let outcome = self.device.submit(&plan).0;
        let actual = self.input_number(index, field_id);
        self.reconcile_channel_number(id, field_id, requested, outcome, actual);
        outcome
    }

    /// Reconcile one model-owned input numeric field from the write outcome
    /// and read-back.
    fn reconcile_channel_number(
        &mut self,
        id: crate::mixer_model::ChannelId,
        field_id: FieldId,
        requested: f32,
        outcome: WriteOutcome,
        actual: Option<f32>,
    ) {
        let Some(field) = self
            .state
            .channels
            .get_mut(&id)
            .and_then(|channel| channel.fields.get_mut(&field_id))
        else {
            return;
        };
        match outcome {
            // An acknowledged write trusts the requested value. The
            // immediate read-back lagging the device cache is not a
            // divergence: substituting it served a stale value that the
            // next poll flipped back, oscillating the served leaf
            // around the true one (visible as fader jitter on remote
            // drags). The poll reconcile stays the authority for
            // genuine divergence.
            WriteOutcome::Acked => {
                if actual.is_some_and(|value| value != requested) {
                    log::debug!(
                        "channel {field_id:?}: acked write, read-back {actual:?} still lagging"
                    );
                }
                field.value = Value::Number(requested);
                field.meta.sync = Sync::InSync;
            }
            _ => {
                log::warn!(
                    "channel {field_id:?} did not confirm: {outcome:?}, read-back {actual:?}"
                );
                if let Some(actual) = actual {
                    field.value = Value::Number(actual);
                    field.meta.sync = Sync::Divergent;
                } else {
                    field.meta.sync = Sync::Unverifiable;
                }
            }
        }
    }

    /// Confirm the model's input numeric fields from the device read-back.
    fn reconcile_input_numbers(&mut self, force: bool) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.inputs().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for &field_id in Self::INPUT_NUMBER_FIELDS {
                let Some(actual) = self.input_number(index, field_id) else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get_mut(&id)
                    .and_then(|channel| channel.fields.get_mut(&field_id))
                else {
                    continue;
                };
                if !force && field.meta.sync == Sync::Pending {
                    continue;
                }
                field.value = Value::Number(actual);
                field.meta.sync = Sync::InSync;
            }
        }
    }

    /// Serve the host-owned layout leaves from the typed state.
    ///
    /// The legacy serializer emits the default zero for `0x0030` and
    /// `0x0033`.  The typed model is authoritative for both, including the
    /// hidden side of a linked pair.
    fn overlay_layout_fields(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let order = self.device.output_display_order();
        let mut put = |key: [u8; 4], value: f32| {
            if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                record.1 = f32_value(value);
            } else {
                records.push((key, f32_value(value)));
            }
        };
        for (family, block, count) in [
            (Family::Input, 0u8, self.device.inputs().len()),
            (Family::Playback, 1, self.device.playbacks().len()),
        ] {
            for index in 0..count {
                let Some(id) = mixer_projection::family_id(profile, family, index) else {
                    continue;
                };
                let Some(channel) = self.state.channels.get(&id) else {
                    continue;
                };
                for (field, property) in [
                    (FieldId::HideState, 0x0030u16),
                    (FieldId::Reserved1, 0x0033u16),
                ] {
                    let Some(field) = channel.fields.get(&field) else {
                        continue;
                    };
                    if field.meta.sync != Sync::InSync {
                        continue;
                    }
                    let Value::Number(number) = field.value else {
                        continue;
                    };
                    put(
                        crate::state_map::channel_key(block, index as u8, property, 0),
                        number,
                    );
                }
            }
        }
        for index in 0..self.device.outputs().len() {
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
                continue;
            };
            let Some(channel) = self.state.channels.get(&id) else {
                continue;
            };
            let wire = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
            for (field, property) in [
                (FieldId::HideState, 0x0030u16),
                (FieldId::Reserved1, 0x0033u16),
            ] {
                let Some(field) = channel.fields.get(&field) else {
                    continue;
                };
                if field.meta.sync != Sync::InSync {
                    continue;
                }
                let Value::Number(number) = field.value else {
                    continue;
                };
                put(
                    crate::state_map::channel_key(
                        serialize::BLOCK_SOURCE_OUTPUT,
                        wire,
                        property,
                        0,
                    ),
                    number,
                );
            }
        }
    }

    /// Serve the authoritative input numeric fields when the model and device
    /// agree.
    fn overlay_input_numbers(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in 0..self.device.inputs().len() {
            let Some(id) = mixer_projection::family_id(profile, Family::Input, index) else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            for &field_id in Self::INPUT_NUMBER_FIELDS {
                let Some(property) =
                    crate::remote_map::channel_property(Family::Input, field_id)
                else {
                    continue;
                };
                let Some(field) = self
                    .state
                    .channels
                    .get(&id)
                    .and_then(|channel| channel.fields.get(&field_id))
                else {
                    continue;
                };
                if field.meta.sync != Sync::InSync {
                    continue;
                }
                let Value::Number(number) = field.value else {
                    continue;
                };
                if self.input_number(index, field_id) != Some(number) {
                    continue;
                }
                // The hidden side of a linked pair serves only the mono
                // device fields; the rest of its strip belongs to no
                // displayed channel.
                if self.displayed_channel(0, index).is_none()
                    && !crate::reset_defaults::HIDDEN_FIELDS.contains(&property)
                {
                    continue;
                }
                let key = crate::state_map::channel_key(0, index as u8, property, 0);
                let value = f32_value(number);
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// The model channel identity of one internal device channel index.
    fn label_model_channel(&self, block: u8, internal: usize) -> Option<crate::mixer_model::ChannelId> {
        let profile = mixer_profile::for_device(self.device.as_device());
        match block {
            0 => mixer_projection::family_id(profile, Family::Input, internal),
            1 => mixer_projection::family_id(profile, Family::Playback, internal),
            2 => mixer_projection::output_id(self.device.as_device(), profile, internal),
            _ => None,
        }
    }

    /// The text of a 16-byte channel name buffer, cut at the first NUL.
    fn label_text(buffer: &[u8; 16]) -> String {
        let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(16);
        String::from_utf8_lossy(&buffer[..end]).to_string()
    }

    fn label_buffer(text: &str) -> [u8; 16] {
        let mut buffer = [0u8; 16];
        for (slot, byte) in text.as_bytes().iter().take(16).enumerate() {
            buffer[slot] = *byte;
        }
        buffer
    }

    /// Seed a channel's name buffer from the label the model already carries.
    fn seed_name_buffer(&self, block: u8, internal: usize) -> [u8; 16] {
        let Some(id) = self.label_model_channel(block, internal) else {
            return [0u8; 16];
        };
        let text = self
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Label))
            .and_then(|field| match &field.value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        Self::label_buffer(text)
    }

    /// Write the model's user label of one channel.
    fn set_model_label(&mut self, block: u8, internal: usize, text: &str) {
        let Some(id) = self.label_model_channel(block, internal) else {
            return;
        };
        let channel = self.state.channels.entry(id).or_default();
        channel.fields.insert(
            FieldId::Label,
            FieldValue {
                value: Value::Text(text.to_string()),
                meta: ValueMeta::new(
                    Authority::Host,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
    }

    /// Apply one 4-byte channel name chunk.  A channel name is four chunks:
    /// property `0x0001`, `0x0101`, `0x0201` and `0x0301`.
    fn write_name_chunk(
        &mut self,
        block: u8,
        internal: usize,
        property: u16,
        value: [u8; 4],
    ) -> bool {
        if property & 0xff != 0x0001 {
            return false;
        }
        let chunk = (property >> 8) as usize;
        if chunk >= 4 {
            return false;
        }
        // The hidden odd side of a linked pair has no served name.
        if self.displayed_channel(block, internal).is_none() {
            return true;
        }
        let key = (block, internal as u8);
        let seed = match self.name_buffers.get(&key).copied() {
            Some(buffer) => buffer,
            None => self.seed_name_buffer(block, internal),
        };
        let buffer = self.name_buffers.entry(key).or_insert(seed);
        buffer[chunk * 4..chunk * 4 + 4].copy_from_slice(&value);
        let text = Self::label_text(buffer);
        self.set_model_label(block, internal, &text);
        true
    }

    /// Re-apply the stored user labels after a state refresh replaced the
    /// projected channel values.
    fn apply_labels_to_model(&mut self) {
        let labels: Vec<(u8, u8, String)> = self
            .name_buffers
            .iter()
            .map(|(&(block, internal), buffer)| (block, internal, Self::label_text(buffer)))
            .collect();
        for (block, internal, text) in labels {
            self.set_model_label(block, internal as usize, &text);
        }
    }

    /// Forget every user label: the name buffers and every model label
    /// field, however it was set. Served name records become empty and
    /// the client draws its factory names, as after the host Reset
    /// channel names action.
    fn clear_user_labels(&mut self) {
        let keys: Vec<(u8, u8)> = self.name_buffers.keys().copied().collect();
        self.name_buffers.clear();
        for (block, internal) in keys {
            self.set_model_label(block, internal as usize, "");
        }
        let labelled: Vec<crate::mixer_model::ChannelId> = self
            .state
            .channels
            .iter()
            .filter(|(_, channel)| {
                channel
                    .fields
                    .get(&FieldId::Label)
                    .is_some_and(|field| match &field.value {
                        Value::Text(text) => !text.is_empty(),
                        _ => false,
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        for id in labelled {
            let channel = self.state.channels.entry(id).or_default();
            channel.fields.insert(
                FieldId::Label,
                FieldValue {
                    value: Value::Text(String::new()),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        }
    }

    /// Take the user labels from a typed mixer document into the name store.
    fn load_labels_from_mixer(&mut self, mixer: &MixerState) {
        self.name_buffers.clear();
        let profile = mixer_profile::for_device(self.device.as_device());
        let mut found = Vec::new();
        for (input, _) in self.device.inputs().iter().enumerate() {
            if let Some(id) = mixer_projection::family_id(profile, Family::Input, input) {
                found.push((0u8, input, id));
            }
        }
        for (playback, _) in self.device.playbacks().iter().enumerate() {
            if let Some(id) = mixer_projection::family_id(profile, Family::Playback, playback) {
                found.push((1u8, playback, id));
            }
        }
        for (output, _) in self.device.outputs().iter().enumerate() {
            if let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, output) {
                found.push((2u8, output, id));
            }
        }
        for (block, internal, id) in found {
            let text = mixer
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Label))
                .and_then(|field| match &field.value {
                    Value::Text(text) if !text.is_empty() => Some(text.clone()),
                    _ => None,
                });
            if let Some(text) = text {
                self.name_buffers
                    .insert((block, internal as u8), Self::label_buffer(&text));
            }
        }
    }

    /// Serve the stored user labels over the empty name records.
    fn overlay_labels(&self, records: &mut Vec<Record>) {
        for (&(block, internal), buffer) in &self.name_buffers {
            let Some(wire) = self.displayed_channel(block, internal as usize) else {
                continue;
            };
            for chunk in 0..4usize {
                let property = 0x0001u16 + ((chunk as u16) << 8);
                let mut value = [0u8; 4];
                value.copy_from_slice(&buffer[chunk * 4..chunk * 4 + 4]);
                let key = crate::state_map::channel_key(block, wire as u8, property, 0);
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// Apply the typed channel trim values to the device model.
    fn apply_mixer_trims(&mut self, mixer: &MixerState) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let mut trims = Vec::new();
        for (input, _) in self.device.inputs().iter().enumerate() {
            if let Some(id) = mixer_projection::family_id(profile, Family::Input, input) {
                trims.push((0u8, input, id));
            }
        }
        for (playback, _) in self.device.playbacks().iter().enumerate() {
            if let Some(id) = mixer_projection::family_id(profile, Family::Playback, playback) {
                trims.push((1u8, playback, id));
            }
        }
        for (output, _) in self.device.outputs().iter().enumerate() {
            if let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, output) {
                trims.push((2u8, output, id));
            }
        }
        for (block, index, id) in trims {
            let Some(value) = mixer
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::ChannelTrim))
                .and_then(|field| match field.value {
                    Value::Number(value) => Some(value),
                    _ => None,
                })
            else {
                continue;
            };
            let channel = match block {
                0 => ChannelId::Input(index),
                1 => ChannelId::Playback(index),
                2 => ChannelId::Output(index),
                _ => continue,
            };
            if let Err(error) = self.device.submit_now(WriteOp::Trim { channel, db: value }) {
                log::warn!("input trim {index} restore failed: {error}");
            }
        }
    }

    /// Apply the stored user labels to a mixer snapshot before it is written.
    fn apply_labels_to_state(&self, mixer: &mut MixerState) {
        for (&(block, internal), buffer) in &self.name_buffers {
            let Some(id) = self.label_model_channel(block, internal as usize) else {
                continue;
            };
            let text = Self::label_text(buffer);
            mixer.channels.entry(id).or_default().fields.insert(
                FieldId::Label,
                FieldValue {
                    value: Value::Text(text),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
        }
    }

    /// The display channel of one internal channel, or `None` when the odd
    /// side of a linked pair is not displayed.
    fn displayed_channel(&self, block: u8, internal: usize) -> Option<usize> {
        let linked = match block {
            0 => self.device.input_pair_linked(internal / 2),
            1 => self.device.playback_linked(internal / 2),
            2 => self.device.output_linked(internal / 2),
            _ => return None,
        };
        if internal % 2 == 1 && linked {
            return None;
        }
        Some(match block {
            2 => {
                let order = self.device.output_display_order();
                let pair = internal / 2;
                let display = order.get(pair).copied().unwrap_or(pair);
                display * 2 + internal % 2
            }
            _ => internal,
        })
    }

    /// Seed the host-only leaves at their descriptor defaults for every
    /// channel.  Hidden odd sides are stored too; the serializer filters them
    /// by the current link state.
    fn seed_host_fields(&mut self) {
        let families = [
            (0u8, self.device.inputs().len()),
            (1, self.device.playbacks().len()),
            (2, self.device.outputs().len()),
        ];
        for (block, count) in families {
            for channel in 0..count {
                let Some(display) = self.displayed_channel(block, channel) else {
                    continue;
                };
                for property in 0..=0x54u16 {
                    if let Some(default) = Self::host_only(block, property) {
                        self.host_fields.insert(
                            crate::state_map::channel_key(
                                block,
                                display as u8,
                                property,
                                0,
                            ),
                            default,
                        );
                    }
                }
            }
        }
    }

    /// Reset the host-only leaves in `[start, end]` for every channel.
    fn reset_host_fields(&mut self, start: u16, end: u16) {
        let families = [
            (0u8, self.device.inputs().len()),
            (1, self.device.playbacks().len()),
            (2, self.device.outputs().len()),
        ];
        for (block, count) in families {
            for channel in 0..count {
                let Some(display) = self.displayed_channel(block, channel) else {
                    continue;
                };
                for property in start..=end {
                    if let Some(default) = Self::host_only(block, property) {
                        self.host_fields.insert(
                            crate::state_map::channel_key(
                                block,
                                display as u8,
                                property,
                                0,
                            ),
                            default,
                        );
                    }
                }
            }
        }
    }

    /// Add records that the serializer does not yet produce.
    pub fn with_extra(mut self, extra: Vec<Record>) -> Self {
        for (key, value) in extra {
            if let Some((base, slot, chunk)) = serialize::block5_chunk(self.device.as_device(), &key) {
                self.write_block5_chunk(base, slot, chunk, value);
            } else if let Some(block) = crate::state_map::cell_source_block(&key) {
                if key[0] <= 2 {
                    let cell = self
                        .cells
                        .entry((block, key[2], key[1]))
                        .or_default();
                    match key[0] {
                        0 => cell.level = value_f32(&value),
                        1 => cell.pan = value_f32(&value),
                        _ => cell.flags = value_f32(&value),
                    }
                    cell.materialised = true;
                }
            } else {
                self.extra.push((key, value));
            }
        }
        self.sync_main_cells();
        self
    }

    /// Store one chunk of a block 5 slot in the global name buffer. A
    /// chunk-0 write zeroes the buffer first; a chunk-7 write commits
    /// the whole buffer to the slot of the chunk-7 key. Chunks of other
    /// slots written in between replace the buffer at their index and
    /// persist into the next sequence, as on the host.
    fn write_block5_chunk(&mut self, base: u16, slot: u16, chunk: u16, value: [u8; 4]) {
        if chunk == 0 {
            self.block5_pending = [0u8; 32];
        }
        let start = chunk as usize * 4;
        self.block5_pending[start..start + 4].copy_from_slice(&value);
        if chunk == 7 {
            self.block5.insert((base, slot), self.block5_pending);
        }
    }

    /// Every block 5 name-chunk record of this model.
    fn block5_records(&self) -> Vec<Record> {
        let mut records = Vec::with_capacity(self.block5.len() * 8);
        for (&(base, slot), buffer) in &self.block5 {
            for chunk in 0..8u16 {
                let property = base + 0x100 * chunk + slot;
                let start = chunk as usize * 4;
                let mut value = [0u8; 4];
                value.copy_from_slice(&buffer[start..start + 4]);
                records.push((serialize::block5_key(property), value));
            }
        }
        records
    }

    /// Whether an opaque record belongs to the hidden side of a linked pair
    /// and is not one of the three mono fields the host keeps there.
    fn extra_is_hidden_channel_field(&self, key: &[u8; 4]) -> bool {
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let block = (element >> 12) & 7;
        if block > 2 {
            return false;
        }
        let channel = ((element >> 4) & 0xff) as usize;
        let linked = match block {
            0 => self.device.input_pair_linked(channel / 2),
            1 => self.device.playback_linked(channel / 2),
            2 => {
                let internal = display_to_internal(self.device.as_device(), channel);
                self.device.output_linked(internal / 2)
            }
            _ => return false,
        };
        let displayed = channel % 2 == 0 || !linked;
        if displayed {
            return false;
        }
        let property = key[0] as u16 | (key[1] as u16) << 8;
        !crate::reset_defaults::HIDDEN_FIELDS.contains(&property)
    }

    /// Whether an opaque fader record belongs to the hidden odd side of a
    /// linked output pair.  A linked pair serves one fader on its even
    /// channel; an odd-side record is not part of the served state.
    fn extra_is_hidden_output_fader(&self, key: &[u8; 4]) -> bool {
        if key[3] & 0x7f != 0x42 {
            return false;
        }
        let display = key[2] as usize;
        if display % 2 == 0 {
            return false;
        }
        let internal = display_to_internal(self.device.as_device(), display);
        self.device.output_linked(internal / 2)
    }

    /// Keep one record the model does not interpret, replacing an earlier
    /// value for the same key.
    fn remember_extra(&mut self, key: [u8; 4], value: [u8; 4]) {
        if let Some(entry) = self.extra.iter_mut().find(|(existing, _)| *existing == key) {
            entry.1 = value;
        } else {
            self.extra.push((key, value));
        }
    }

    /// Store the current submix destination from a fader click.
    ///
    /// A fader property-2 set carries the selected submix in the key's high
    /// property byte.  The host serves it as block-5 `0x0032`; a Remote that
    /// follows the host submix reads it from there.
    fn set_current_submix(&mut self, dest: u8) {
        if self.loading || self.scene_apply {
            return;
        }
        self.remember_extra(
            crate::serialize::block5_key(0x0032),
            crate::record::f32_value(dest as f32),
        );
    }

    /// Apply a fader property-2 mask to the stored group membership.
    ///
    /// Bits 12..15 are Fader Groups 1..4 and bit 16 is the free group.  The
    /// mask is the client's membership for the addressed channel.
    fn apply_fader_mask(&mut self, channel: crate::mixer_model::ChannelId, mask: u32) {
        if self.loading || self.scene_apply {
            return;
        }
        self.groups.set_fader_mask(channel, mask);
    }

    /// Clear the stored-group bits and restore the free-group bit after a
    /// Total Reset.
    ///
    /// The Groups card owns the stored groups, so bits 12..15 leave the
    /// served masks.  The global fader group survives; every member keeps
    /// bit 16.
    fn reset_fader_masks(&mut self) {
        use crate::mixer_model::CellFlags;

        let global = self.groups.global_members().clone();
        let free = crate::groups::FREE_FADER_BIT;
        // Clear the four stored-group bits.  Bit 16 is the global group and
        // stays.
        let stored = crate::groups::FADER_GROUP_MASK & !free;

        for (id, channel) in self.state.channels.iter_mut() {
            let Some(field) = channel.fields.get_mut(&FieldId::OutputFaderProperty) else {
                continue;
            };
            if let Value::Number(number) = field.value {
                let keep = (number.round() as i64 as u32) & !stored;
                let add = if global.contains(id) { free } else { 0 };
                field.value = Value::Number((keep | add) as f32);
            }
        }

        let updates: Vec<((u8, u8, u8), bool)> = self
            .cells
            .keys()
            .map(|&(block, source, dest)| {
                let member = self
                    .model_channel_id(block, source as usize)
                    .map(|id| global.contains(&id))
                    .unwrap_or(false);
                ((block, source, dest), member)
            })
            .collect();
        for (key, member) in updates {
            if let Some(cell) = self.cells.get_mut(&key) {
                let keep = (cell.flags.round() as i64 as u32) & !stored;
                cell.flags = (keep | if member { free } else { 0 }) as f32;
            }
        }

        let updates: Vec<((crate::mixer_model::Source, crate::mixer_model::Destination), bool)> = self
            .state
            .cells
            .iter()
            .map(|(key, _)| {
                let member = match key.0 {
                    crate::mixer_model::Source::Channel(id) => global.contains(&id),
                };
                (*key, member)
            })
            .collect();
        for (key, member) in updates {
            if let Some(cell) = self.state.cells.get_mut(&key) {
                let bits = match cell.flags.value {
                    Value::Flags(flags) => flags.bits(),
                    Value::Number(number) => number.round() as i64 as u32,
                    _ => 0,
                };
                let keep = bits & !stored;
                cell.flags.value = Value::Flags(CellFlags::from_bits(
                    keep | if member { free } else { 0 },
                ));
            }
        }
    }

    /// Store one layout slot from the current hide state.
    ///
    /// The layout slots are host presentation state.  A store captures the
    /// hide state of every channel and sets the slot's bit in the channel
    /// layout mask.  A linked pair is marked on both lanes.  Layout state is
    /// not part of the mixer undo history.
    /// Store the complete live state into a snapshot slot.  The payload
    /// is a live-state document with the snapshot slots emptied, so
    /// slots never nest.  The command is always consumed.
    fn store_snapshot(&mut self, value: f32) -> bool {
        let slot = value as i64;
        if !(0..8).contains(&slot) {
            return true;
        }
        let saved = std::mem::take(&mut self.snapshots);
        let bytes = self.persist_live_state();
        self.snapshots = saved;
        // A snapshot carries mixer values only: strip the hide/mask
        // fields from the stored payload (recall also preserves the
        // current hide state, which covers legacy payloads).
        let bytes = strip_snapshot_hide(&bytes).unwrap_or(bytes);
        self.snapshots[slot as usize] = Some(bytes);
        // Store marks the slot current, as recall does (decoded store
        // tail writes block-3 leaf 0 = slot+1; capture-verified).
        self.snapshot_current = slot as u32 + 1;
        true
    }

    /// Recall a snapshot slot through the typed-load transition.  The
    /// preset pool, layouts, groups and block-5 names are host state the
    /// snapshot does not own, so the current stores replace the payload's
    /// before the load.  An empty slot changes nothing.  The command is
    /// always consumed; a recall sets block-3 `0x0000` to the one-based
    /// slot.
    fn recall_snapshot(&mut self, value: f32) -> bool {
        let slot = value as i64;
        if !(0..8).contains(&slot) {
            return true;
        }
        let slot = slot as usize;
        let Some(payload) = self.snapshots[slot].clone() else {
            return true;
        };
        let mut document: crate::live_state::Document =
            match serde_json::from_slice(&payload) {
                Ok(document) => document,
                Err(error) => {
                    log::warn!("snapshot slot {slot} does not parse: {error}");
                    return true;
                }
            };
        let Some(host) = document.host.as_mut() else {
            log::warn!("snapshot slot {slot} has no host stores");
            return true;
        };
        let current = self.host_document();
        host.block5 = current.block5;
        host.presets = current.presets;
        host.layouts = current.layouts;
        host.groups = current.groups;
        host.global_fader_members = current.global_fader_members;
        host.global_fader_enabled = current.global_fader_enabled;
        host.free_fader = current.free_fader;
        host.snapshots = current.snapshots;
        host.snapshot_current = current.snapshot_current;
        // A snapshot carries mixer values only (Remote spec §4.12.4):
        // hide state and layout masks are live host layout state, not
        // snapshot content.  Preserve the current fields across the
        // load so a recall never changes the served hide state.
        let hide_now: Vec<(crate::mixer_model::ChannelId, crate::mixer_model::FieldValue)> =
            self.state
                .channels
                .iter()
                .filter_map(|(id, channel)| {
                    channel
                        .fields
                        .get(&FieldId::HideState)
                        .map(|v| (*id, v.clone()))
                })
                .collect();
        let mask_now: Vec<(crate::mixer_model::ChannelId, crate::mixer_model::FieldValue)> =
            self.state
                .channels
                .iter()
                .filter_map(|(id, channel)| {
                    channel
                        .fields
                        .get(&FieldId::Reserved1)
                        .map(|v| (*id, v.clone()))
                })
                .collect();
        // LoadRecPlaywSnap defaults off in the RME host: a recall does
        // not change RecordEnable/PlayChannel on input and output
        // channels (playback channels apply unconditionally).  TCS
        // behavior matches the default: preserve the current values.
        let rec_now: Vec<(crate::mixer_model::ChannelId, crate::mixer_model::FieldValue)> =
            self.state
                .channels
                .iter()
                .filter(|(id, _)| id.family != crate::mixer_model::Family::Playback)
                .filter_map(|(id, channel)| {
                    channel
                        .fields
                        .get(&FieldId::Record)
                        .map(|v| (*id, v.clone()))
                })
                .collect();
        let play_now: Vec<(crate::mixer_model::ChannelId, crate::mixer_model::FieldValue)> =
            self.state
                .channels
                .iter()
                .filter(|(id, _)| id.family != crate::mixer_model::Family::Playback)
                .filter_map(|(id, channel)| {
                    channel
                        .fields
                        .get(&FieldId::AutoSet)
                        .map(|v| (*id, v.clone()))
                })
                .collect();
        // Names are excluded from snapshot content (capture-verified):
        // preserve the current served names across the load.
        let label_now: Vec<(crate::mixer_model::ChannelId, crate::mixer_model::FieldValue)> =
            self.state
                .channels
                .iter()
                .filter_map(|(id, channel)| {
                    channel
                        .fields
                        .get(&FieldId::Label)
                        .map(|v| (*id, v.clone()))
                })
                .collect();
        let names_now = self.name_buffers.clone();
        let bytes = match serde_json::to_vec(&document) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("snapshot slot {slot} does not encode: {error}");
                return true;
            }
        };
        match self.load_live_state(&bytes) {
            Ok(_) => {
                for channel in self.state.channels.values_mut() {
                    channel.fields.remove(&FieldId::HideState);
                    channel.fields.remove(&FieldId::Reserved1);
                }
                for (id, value) in hide_now {
                    self.state
                        .channels
                        .entry(id)
                        .or_default()
                        .fields
                        .insert(FieldId::HideState, value);
                }
                for (id, value) in mask_now {
                    self.state
                        .channels
                        .entry(id)
                        .or_default()
                        .fields
                        .insert(FieldId::Reserved1, value);
                }
                for channel in self.state.channels.values_mut() {
                    channel.fields.remove(&FieldId::Label);
                }
                for (id, value) in label_now {
                    self.state
                        .channels
                        .entry(id)
                        .or_default()
                        .fields
                        .insert(FieldId::Label, value);
                }
                for (id, channel) in self.state.channels.iter_mut() {
                    if id.family != crate::mixer_model::Family::Playback {
                        channel.fields.remove(&FieldId::Record);
                        channel.fields.remove(&FieldId::AutoSet);
                    }
                }
                for (id, value) in rec_now {
                    if let Some(channel) = self.state.channels.get_mut(&id) {
                        channel.fields.insert(FieldId::Record, value);
                    }
                }
                for (id, value) in play_now {
                    if let Some(channel) = self.state.channels.get_mut(&id) {
                        channel.fields.insert(FieldId::AutoSet, value);
                    }
                }
                self.name_buffers = names_now;
                self.snapshot_current = slot as u32 + 1;
                true
            }
            Err(error) => {
                log::warn!("snapshot slot {slot} recall failed: {error}");
                true
            }
        }
    }

    fn store_layout(&mut self, value: f32) -> bool {
        let Some(slot) = store_layout_slot(value) else {
            return false;
        };
        let mut members: std::collections::BTreeMap<
            crate::mixer_model::ChannelId,
            f32,
        > = self
            .state
            .channels
            .iter()
            .map(|(id, channel)| {
                let hide = channel
                    .fields
                    .get(&FieldId::HideState)
                    .map(value_number)
                    .unwrap_or(0.0);
                (*id, hide)
            })
            .collect();
        // A linked pair hides together.  Mark both lanes when either lane is
        // hidden so the served mask matches the host.
        for (id, hide) in members.clone() {
            if hide == 1.0 {
                if let Some(partner) = layout_pair_partner(id) {
                    members.insert(partner, 1.0);
                }
            }
        }
        self.layouts[slot] = Some(members.clone());
        for (id, channel) in self.state.channels.iter_mut() {
            let mut mask = channel
                .fields
                .get(&FieldId::Reserved1)
                .map(value_number)
                .unwrap_or(0.0)
                .round() as i64 as u32;
            mask &= !(1 << slot);
            if members.get(id).copied().unwrap_or(0.0) == 1.0 {
                mask |= 1 << slot;
            }
            channel.fields.insert(
                FieldId::Reserved1,
                FieldValue {
                    value: Value::Number(mask as f32),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Never,
                    ),
                },
            );
        }
        // The hidden side of a linked pair still serves the layout mask even
        // when its full strip is not materialised.
        for (id, hide) in &members {
            if *hide != 1.0 {
                continue;
            }
            let Some(partner) = layout_pair_partner(*id) else {
                continue;
            };
            if self.state.channels.contains_key(&partner) {
                continue;
            }
            let channel = self.state.channels.entry(partner).or_default();
            let mut mask = channel
                .fields
                .get(&FieldId::Reserved1)
                .map(value_number)
                .unwrap_or(0.0)
                .round() as i64 as u32;
            mask |= 1 << slot;
            channel.fields.insert(
                FieldId::Reserved1,
                FieldValue {
                    value: Value::Number(mask as f32),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Never,
                    ),
                },
            );
        }
        true
    }

    /// Recall one layout slot into the current hide state.
    fn recall_layout(&mut self, value: f32) -> bool {
        let Some(slot) = recall_layout_slot(value) else {
            return false;
        };
        let Some(members) = self.layouts[slot].clone() else {
            return false;
        };
        for (id, channel) in self.state.channels.iter_mut() {
            let hide = members.get(id).copied().unwrap_or(-1.0);
            channel.fields.insert(
                FieldId::HideState,
                FieldValue {
                    value: Value::Number(hide),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Never,
                    ),
                },
            );
        }
        true
    }

    /// Set one host channel number in the typed state.
    fn set_channel_host_number(
        &mut self,
        id: crate::mixer_model::ChannelId,
        field: FieldId,
        number: f32,
    ) {
        self.state.channels.entry(id).or_default().fields.insert(
            field,
            FieldValue {
                value: Value::Number(number),
                meta: ValueMeta::new(
                    Authority::Host,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Never,
                ),
            },
        );
    }

    /// The device model, mutably. Test and offline-comparison accessor:
    /// production writes go through the gate (`submit`/`submit_now`).
    pub fn device_mut(&mut self) -> &mut D {
        self.device.as_device_mut()
    }

    /// Apply a captured mixer scene to the device model through the gate.
    /// Used by the offline mismatch comparison on a mock backend; the
    /// live scene apply is a scripted plan through the action path.
    pub(crate) fn apply_mixer_scene(
        &mut self,
        scene: &totalcontrol_core::Scene,
    ) -> Result<(), totalcontrol_core::Error> {
        self.device.submit_now(WriteOp::ApplyScene(scene.clone()))
    }

    /// The device model.
    pub fn device(&self) -> &D {
        self.device.as_device()
    }

    /// The fallback of one Main bus cell.  An unrouted source shows the host
    /// display default -65 dB; a routed playback shows its send level.  Pan
    /// and the flag field default to zero.
    fn main_default(source_block: u8, field: u8) -> f32 {
        match field {
            0 if source_block == serialize::BLOCK_SOURCE_INPUT => -65.0,
            0 => 0.0,
            _ => 0.0,
        }
    }

    /// Every source channel: hardware inputs then software playbacks.  Unlike
    /// `serialize::cell_sources`, this includes the hidden odd side of a
    /// linked pair, because the link law folds both members of a pair.
    fn all_sources(&self) -> Vec<(u8, usize)> {
        let mut sources = Vec::new();
        for index in 0..self.device.inputs().len() {
            sources.push((serialize::BLOCK_SOURCE_INPUT, index));
        }
        for index in 0..self.device.playbacks().len() {
            sources.push((serialize::BLOCK_SOURCE_PLAYBACK, index));
        }
        sources
    }

    /// Whether the host serves one cell record.  The source odd side of a
    /// linked pair and the odd side of a linked output pair are hidden.
    fn cell_displayed(&self, source_block: u8, source: usize, dest: usize) -> bool {
        if source % 2 == 1 {
            let linked = match source_block {
                serialize::BLOCK_SOURCE_INPUT => self.device.input_pair_linked(source / 2),
                serialize::BLOCK_SOURCE_PLAYBACK => self.device.playback_linked(source / 2),
                _ => false,
            };
            if linked {
                return false;
            }
        }
        self.destination_displayed(dest)
    }

    /// Whether the host serves one destination row.  The odd row of a linked
    /// output pair is hidden.
    fn destination_displayed(&self, dest: usize) -> bool {
        if dest < HARDWARE_DESTINATION_BASE {
            return true;
        }
        let offset = dest - HARDWARE_DESTINATION_BASE;
        let display_pair = offset / 2;
        let side = offset % 2;
        if side == 1 {
            let order = self.device.output_display_order();
            let internal = order.get(display_pair).copied().unwrap_or(display_pair);
            if self.device.output_linked(internal) {
                return false;
            }
        }
        true
    }

    /// The highest stored level a destination cell can carry.
    ///
    /// A linked destination stores the fader level.  A split destination
    /// stores the mono matrix level; a linked source pair adds the `+6.02 dB`
    /// pair-sum display offset.  The device fader maximum is linear `2.0`.
    fn cell_level_max(&self, source_block: u8, source: usize, dest: usize) -> f32 {
        const FADER_MAX_DB: f32 = 6.0206;
        if dest < HARDWARE_DESTINATION_BASE {
            return FADER_MAX_DB;
        }
        let offset = dest - HARDWARE_DESTINATION_BASE;
        let display_pair = offset / 2;
        let order = self.device.output_display_order();
        let internal = order.get(display_pair).copied().unwrap_or(display_pair);
        if self.device.output_linked(internal) {
            return FADER_MAX_DB;
        }
        let source_linked = match source_block {
            serialize::BLOCK_SOURCE_INPUT => self.device.input_pair_linked(source / 2),
            serialize::BLOCK_SOURCE_PLAYBACK => self.device.playback_linked(source / 2),
            _ => false,
        };
        if source_linked {
            FADER_MAX_DB + 6.02
        } else {
            FADER_MAX_DB
        }
    }

    /// One cell from the store.  Absent cells use the host descriptor
    /// default: level, pan and flags zero.
    fn cell(&self, source_block: u8, source: usize, dest: usize) -> CellValue {
        self.cells
            .get(&(source_block, source as u8, dest as u8))
            .copied()
            .unwrap_or_default()
    }

    /// Record the value a cell had before a Cell transaction touched it.
    fn record_cell_before(&mut self, key: (u8, u8, u8)) {
        if self.cell_undo.is_none() {
            return;
        }
        let before = self.cells.get(&key).copied();
        if let Some(undo) = self.cell_undo.as_mut() {
            undo.entry(key).or_insert(before);
        }
    }

    /// One store cell, mutably.
    fn cell_mut(&mut self, source_block: u8, source: usize, dest: usize) -> &mut CellValue {
        let key = (source_block, source as u8, dest as u8);
        self.record_cell_before(key);
        self.cells.entry(key).or_default()
    }

    /// Store one complete cell value.
    fn set_cell(
        &mut self,
        source_block: u8,
        source: usize,
        dest: usize,
        level: f32,
        pan: f32,
        flags: f32,
    ) {
        let key = (source_block, source as u8, dest as u8);
        self.record_cell_before(key);
        self.cells.insert(
            key,
            CellValue {
                level,
                pan,
                flags,
                materialised: self.cell_displayed(source_block, source, dest),
            },
        );
    }

    /// The trim factor of one hardware input into one output channel.
    ///
    /// A No-Trim destination is excluded.  The factor matches the device's
    /// send writer, so the comparator and the writer share one law.
    fn input_trim_factor(&self, input: usize, output: usize) -> f32 {
        if self
            .device
            .outputs()
            .get(output)
            .is_some_and(|channel| channel.no_trim)
        {
            return 1.0;
        }
        let db = self
            .device
            .inputs()
            .get(input)
            .map(|channel| channel.trim)
            .unwrap_or(0.0);
        10f32.powf(db.clamp(-65.0, 0.0) / 20.0)
    }

    /// Whether a hardware input is muted.  A muted source keeps its stored
    /// send and is not compared or adopted.
    fn input_mix_source_muted(&self, input: usize) -> bool {
        self.device
            .inputs()
            .get(input)
            .map(|channel| channel.mute)
            .unwrap_or(false)
    }

    /// The server cell destination of one internal output pair.
    ///
    /// The unit record is indexed by the internal pair; the server cell store
    /// is indexed by the display pair, so a record pair must pass through
    /// `output_display_order` before the wire destination is formed.
    fn input_mix_destination(&self, pair: usize) -> usize {
        let display = self
            .device
            .output_display_order()
            .iter()
            .position(|candidate| *candidate == pair)
            .unwrap_or(pair);
        HARDWARE_DESTINATION_BASE + display * 2
    }

    /// The hardware-input sends the unit record describes, in the same
    /// source/destination classes the server writes.
    fn input_mix_targets(&self) -> Vec<InputMixTarget> {
        let mut targets = Vec::new();
        let inputs = self.device.inputs().len().min(18);
        for pair in 0..self.device.output_pair_count().min(9) {
            let dest = self.input_mix_destination(pair);
            let linked_destination = self.device.output_linked(pair);
            for input in 0..inputs {
                let linked_source = self.device.input_pair_linked(input / 2);
                if linked_source && input % 2 == 1 {
                    continue;
                }
                if linked_destination {
                    if linked_source {
                        let even = input & !1;
                        let odd = even + 1;
                        if odd >= inputs {
                            continue;
                        }
                        targets.push(InputMixTarget::Pair {
                            even,
                            odd,
                            pair,
                            dest,
                            trim_even: pair * 2,
                            trim_odd: pair * 2 + 1,
                        });
                    } else {
                        targets.push(InputMixTarget::Mono {
                            input,
                            pair,
                            dest,
                            trim_output: Some(pair * 2),
                            split_offset: false,
                            compare_pan: true,
                            split_side: None,
                        });
                    }
                } else if linked_source {
                    // A linked source pair writes the even source to the
                    // left side and the odd source to the right side.  The
                    // split-shape record carries one level per side.
                    let even = input & !1;
                    let odd = even + 1;
                    if odd >= inputs {
                        continue;
                    }
                    targets.push(InputMixTarget::Mono {
                        input: even,
                        pair,
                        dest,
                        trim_output: None,
                        split_offset: true,
                        compare_pan: false,
                        split_side: Some(MixSide::Left),
                    });
                    targets.push(InputMixTarget::Mono {
                        input: odd,
                        pair,
                        dest: dest + 1,
                        trim_output: None,
                        split_offset: true,
                        compare_pan: false,
                        split_side: Some(MixSide::Right),
                    });
                } else {
                    // A split source at a split destination stores the two
                    // side levels in one split-shape record.  Both side cells
                    // are compared and adopted.
                    targets.push(InputMixTarget::Mono {
                        input,
                        pair,
                        dest,
                        trim_output: None,
                        split_offset: false,
                        compare_pan: false,
                        split_side: Some(MixSide::Left),
                    });
                    targets.push(InputMixTarget::Mono {
                        input,
                        pair,
                        dest: dest + 1,
                        trim_output: None,
                        split_offset: false,
                        compare_pan: false,
                        split_side: Some(MixSide::Right),
                    });
                }
            }
        }
        targets
    }

    /// The stored level of one hardware-input cell.  An absent cell is off;
    /// the cell default of 0 dB is not an off value.
    fn input_mix_cell_level(&self, input: usize, dest: usize) -> f32 {
        self.cells
            .get(&(
                serialize::BLOCK_SOURCE_INPUT,
                input as u8,
                dest as u8,
            ))
            .map(|cell| cell.level)
            .unwrap_or(serialize::CELL_OFF_DB)
    }

    /// `InputMixForward` for one mono hardware-input send: the level and pan
    /// words the server input writer would produce from the stored cell.
    fn input_mix_forward_mono_law(
        &self,
        input: usize,
        dest: usize,
        trim_output: Option<usize>,
        split_offset: bool,
        compare_pan: bool,
    ) -> (i16, i8) {
        let cell = self.cell(serialize::BLOCK_SOURCE_INPUT, input, dest);
        let cell_level = self.input_mix_cell_level(input, dest);
        let level = if cell_level <= -65.0 {
            ucx::MINUS_INF_TENTHS
        } else {
            let display = if split_offset {
                cell_level - 6.02
            } else {
                cell_level
            };
            let linear = 10f32.powf(display / 20.0);
            let linear = match trim_output {
                Some(output) => linear * self.input_trim_factor(input, output),
                None => linear,
            };
            if linear <= 0.0 {
                ucx::MINUS_INF_TENTHS
            } else {
                ucx::linear_to_tenths(linear) as i16
            }
        };
        let pan = if compare_pan {
            (cell.pan * 100.0).round().clamp(-100.0, 100.0) as i8
        } else {
            0
        };
        (level, pan)
    }

    /// `InputMixForward` for one linked hardware-input pair: the two record
    /// words the server input writer would produce from the pair cells.
    fn input_mix_forward_pair_law(
        &self,
        even: usize,
        odd: usize,
        dest: usize,
        trim_even: usize,
        trim_odd: usize,
    ) -> ((i16, i8), (i16, i8)) {
        let even_cell = self.cell(serialize::BLOCK_SOURCE_INPUT, even, dest);
        let even_level = self.input_mix_cell_level(even, dest);
        let odd_level = self.input_mix_cell_level(odd, dest);
        let balance = even_cell.pan.clamp(-1.0, 1.0);
        let left = if even_level <= -65.0 {
            0.0
        } else {
            10f32.powf(even_level / 20.0)
        } * self.input_trim_factor(even, trim_even)
            * (1.0 - balance.max(0.0));
        let right = if odd_level <= -65.0 {
            0.0
        } else {
            10f32.powf(odd_level / 20.0)
        } * self.input_trim_factor(odd, trim_odd)
            * (1.0 + balance.min(0.0));
        let word = |linear: f32| {
            if linear <= 0.0 {
                ucx::MINUS_INF_TENTHS
            } else {
                ucx::linear_to_tenths(linear) as i16
            }
        };
        ((word(left), 0), (word(right), 0))
    }

    /// Decode one record's level tenths and pan.  An absent record is off.
    fn input_mix_record_words(record: Option<(u16, u16)>) -> (i16, i8) {
        match record {
            Some((level, pan)) => (
                (level as i16) >> 4,
                (pan as i16).clamp(-100, 100) as i8,
            ),
            None => (ucx::MINUS_INF_TENTHS, 0),
        }
    }

    /// Decode the two record shapes.
    ///
    /// The normal shape carries one level and one pan.  The split shape
    /// carries two 12-bit signed tenths levels: the left side is the high 12
    /// bits of the first word, and the right side is the low 4 bits of the
    /// first word followed by the low byte of the second word.  Bit 3 marks
    /// the split shape.
    fn input_mix_shape(record: Option<(u16, u16)>) -> InputMixShape {
        let Some((level, pan)) = record else {
            return InputMixShape::Off;
        };
        if level & 0x8 != 0 {
            let left = (level as i16) >> 4;
            let right =
                ((((level as u16 & 0xf) << 8) | (pan & 0xff)) as i16) << 4 >> 4;
            InputMixShape::Split {
                left_tenths: left,
                right_tenths: right,
            }
        } else {
            InputMixShape::Normal {
                level_tenths: (level as i16) >> 4,
                pan: (pan as i16).clamp(-100, 100) as i8,
            }
        }
    }

    /// One side of a record in dB.  A normal-shape record at a split
    /// destination is parsed with the equal-power pan law.  A side at or
    /// below the off encoding (-650 tenths) is the host off sentinel in
    /// either shape, as the normal-record branch already maps it.
    fn input_mix_side_db(record: Option<(u16, u16)>, side: MixSide) -> f32 {
        match Self::input_mix_shape(record) {
            InputMixShape::Off => serialize::CELL_OFF_DB,
            InputMixShape::Split {
                left_tenths,
                right_tenths,
            } => {
                let tenths = match side {
                    MixSide::Left => left_tenths,
                    MixSide::Right => right_tenths,
                };
                if tenths <= ucx::MINUS_INF_TENTHS {
                    serialize::CELL_OFF_DB
                } else {
                    tenths as f32 / 10.0
                }
            }
            InputMixShape::Normal { level_tenths, pan } => {
                if level_tenths <= ucx::MINUS_INF_TENTHS {
                    return serialize::CELL_OFF_DB;
                }
                let amp = 10f32.powf(level_tenths as f32 / 200.0);
                let pan = pan as f32 / 100.0;
                let theta = match side {
                    MixSide::Left => (1.0 - pan) * std::f32::consts::FRAC_PI_4,
                    MixSide::Right => (1.0 + pan) * std::f32::consts::FRAC_PI_4,
                };
                let linear = amp * theta.sin();
                if linear <= 0.0 {
                    serialize::CELL_OFF_DB
                } else {
                    20.0 * linear.log10()
                }
            }
        }
    }

    fn input_mix_message(
        input: usize,
        pair: usize,
        device: (i16, i8),
        expected: (i16, i8),
        compare_pan: bool,
    ) -> String {
        if compare_pan {
            format!(
                "AN{} -> {} send: device {:.1} dB / pan {}, TotalControl {:.1} dB / pan {}",
                input + 1,
                output_pair_label(pair),
                device.0 as f32 / 10.0,
                device.1,
                expected.0 as f32 / 10.0,
                expected.1
            )
        } else {
            format!(
                "AN{} -> {} send: device {:.1} dB, TotalControl {:.1} dB",
                input + 1,
                output_pair_label(pair),
                device.0 as f32 / 10.0,
                expected.0 as f32 / 10.0
            )
        }
    }

    /// Compare the unit's stored hardware-input records with the server cells.
    ///
    /// The comparison is a word round-trip: it builds the record words the
    /// server's input writer would produce for the stored cells and compares
    /// them with the dump.  The tolerance is `0.07 dB` for level and `0.007`
    /// for pan, which on the integer words is an exact match.
    pub(crate) fn input_mix_differences(&self, dump: &UcxDump) -> Vec<String> {
        let Some(order) =
            compiled_law_order(TransitionKind::InputMix, Direction::Any, LawContext::ANY)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for law in order {
            match law {
                LawId::InputMixCompare => {
                    out = self.input_mix_compare_law(dump);
                }
                // Compare calls the forward body for each target; the other
                // laws belong to the adopt row path.
                LawId::InputMixForward | LawId::InputMixInverse | LawId::InputMixAdopt => {}
                other => {
                    log::warn!("InputMix row contains an unsupported law: {other:?}")
                }
            }
        }
        out
    }

    fn input_mix_compare_law(&self, dump: &UcxDump) -> Vec<String> {
        let mut out = Vec::new();
        if dump.words.is_empty() {
            return out;
        }
        for target in self.input_mix_targets() {
            match target {
                InputMixTarget::Mono {
                    input,
                    pair,
                    dest,
                    trim_output,
                    split_offset,
                    compare_pan,
                    split_side,
                } => {
                    if self.input_mix_source_muted(input) {
                        continue;
                    }
                    let record = dump.input_mix_record(pair, input);
                    if let Some(side) = split_side {
                        let offset = if split_offset { 6.02 } else { 0.0 };
                        let device =
                            Self::input_mix_side_db(record, side) + offset;
                        let expected = self.input_mix_cell_level(input, dest);
                        let both_off = device <= -65.0 && expected <= -65.0;
                        if !both_off && (device - expected).abs() > 0.07 {
                            let side_name = match side {
                                MixSide::Left => "left",
                                MixSide::Right => "right",
                            };
                            out.push(format!(
                                "AN{} -> {} {side_name} side: device {:.2} dB, TotalControl {:.2} dB",
                                input + 1,
                                output_pair_label(pair),
                                device,
                                expected
                            ));
                        }
                        continue;
                    }
                    let expected = self.input_mix_forward_mono_law(
                        input,
                        dest,
                        trim_output,
                        split_offset,
                        compare_pan,
                    );
                    let device = Self::input_mix_record_words(record);
                    // An off send has no meaningful pan word.  Compare the
                    // pan only when both sides carry a level.
                    let compare_pan = compare_pan
                        && expected.0 > ucx::MINUS_INF_TENTHS
                        && device.0 > ucx::MINUS_INF_TENTHS;
                    let differs = device.0 != expected.0
                        || (compare_pan && device.1 != expected.1);
                    if differs {
                        out.push(Self::input_mix_message(
                            input,
                            pair,
                            device,
                            expected,
                            compare_pan,
                        ));
                    }
                }
                InputMixTarget::Pair {
                    even,
                    odd,
                    pair,
                    dest,
                    trim_even,
                    trim_odd,
                } => {
                    if self.input_mix_source_muted(even) {
                        continue;
                    }
                    let (expected_even, expected_odd) = self.input_mix_forward_pair_law(
                        even, odd, dest, trim_even, trim_odd,
                    );
                    let device_even = Self::input_mix_record_words(
                        dump.input_mix_record(pair, even),
                    );
                    let device_odd = Self::input_mix_record_words(
                        dump.input_mix_record(pair, odd),
                    );
                    if device_even.0 != expected_even.0 {
                        out.push(Self::input_mix_message(
                            even,
                            pair,
                            device_even,
                            expected_even,
                            false,
                        ));
                    }
                    if device_odd.0 != expected_odd.0 {
                        out.push(Self::input_mix_message(
                            odd,
                            pair,
                            device_odd,
                            expected_odd,
                            false,
                        ));
                    }
                }
            }
        }
        out
    }

    /// One record's host gain before trim.  A missing or off record is zero.
    fn input_mix_record_gain(
        &self,
        record: Option<(u16, u16)>,
        input: usize,
        output: usize,
    ) -> f32 {
        let (level, _) = Self::input_mix_record_words(record);
        if level <= ucx::MINUS_INF_TENTHS {
            return 0.0;
        }
        let linear = 10f32.powf(level as f32 / 200.0);
        linear / self.input_trim_factor(input, output)
    }

    /// Store one adopted hardware-input cell and return whether it changed.
    fn set_input_mix_cell(
        &mut self,
        input: usize,
        dest: usize,
        level: f32,
        pan: Option<f32>,
    ) -> bool {
        let before = self.cell(serialize::BLOCK_SOURCE_INPUT, input, dest);
        let next = CellValue {
            level,
            pan: pan.unwrap_or(before.pan),
            flags: before.flags,
            materialised: self.cell_displayed(serialize::BLOCK_SOURCE_INPUT, input, dest),
        };
        if (before.level - next.level).abs() < 0.0001
            && (before.pan - next.pan).abs() < 0.0001
        {
            return false;
        }
        self.cells
            .insert((serialize::BLOCK_SOURCE_INPUT, input as u8, dest as u8), next);
        self.sync_cell(Family::Input, input, dest);
        true
    }

    /// Adopt the unit's stored hardware-input records into the server cells.
    ///
    /// This is the inverse law for the classes the comparator checks.  It
    /// returns the number of changed cells and rebuilds the derived Main row.
    pub(crate) fn adopt_input_mix(&mut self, dump: &UcxDump) -> usize {
        let Some(order) =
            compiled_law_order(TransitionKind::InputMix, Direction::Any, LawContext::ANY)
        else {
            return 0;
        };
        let before = self.state.clone();
        let mut adoptions = Vec::new();
        let mut changed = 0;
        for law in order {
            match law {
                LawId::InputMixInverse => {
                    adoptions = self.input_mix_inverse_law(dump);
                }
                LawId::InputMixAdopt => {
                    changed = self.input_mix_adopt_law(&adoptions);
                }
                LawId::InputMixForward | LawId::InputMixCompare => {}
                other => {
                    log::warn!("InputMix row contains an unsupported law: {other:?}")
                }
            }
        }
        self.finish_law_transition(TransitionKind::InputMix, &before);
        changed
    }

    /// `InputMixInverse`: solve the unit records into the cells they describe.
    ///
    /// This body is read-only.  It returns the values the adopt law stores, so
    /// the inverse and the store are separate steps of the row.
    fn input_mix_inverse_law(&self, dump: &UcxDump) -> Vec<InputMixAdoption> {
        let mut adoptions = Vec::new();
        for target in self.input_mix_targets() {
            match target {
                InputMixTarget::Mono {
                    input,
                    pair,
                    dest,
                    trim_output,
                    split_offset,
                    compare_pan,
                    split_side,
                } => {
                    if self.input_mix_source_muted(input) {
                        continue;
                    }
                    let record = dump.input_mix_record(pair, input);
                    if let Some(side) = split_side {
                        let offset = if split_offset { 6.02 } else { 0.0 };
                        let level = Self::input_mix_side_db(record, side) + offset;
                        adoptions.push(InputMixAdoption {
                            input,
                            dest,
                            level,
                            pan: None,
                        });
                        continue;
                    }
                    let (tenths, pan) = Self::input_mix_record_words(record);
                    let gain = if tenths <= ucx::MINUS_INF_TENTHS {
                        0.0
                    } else {
                        10f32.powf(tenths as f32 / 200.0)
                    };
                    let gain = match trim_output {
                        Some(output) => gain / self.input_trim_factor(input, output),
                        None => gain,
                    };
                    let level = if gain <= 0.0 {
                        if split_offset {
                            serialize::SPLIT_OFF_DB
                        } else {
                            serialize::CELL_OFF_DB
                        }
                    } else {
                        serialize::linear_to_db(gain)
                            + if split_offset { 6.02 } else { 0.0 }
                    };
                    adoptions.push(InputMixAdoption {
                        input,
                        dest,
                        level,
                        pan: compare_pan.then_some(pan as f32 / 100.0),
                    });
                }
                InputMixTarget::Pair {
                    even,
                    odd,
                    pair,
                    dest,
                    trim_even,
                    trim_odd,
                } => {
                    if self.input_mix_source_muted(even) {
                        continue;
                    }
                    let a = self.input_mix_record_gain(
                        dump.input_mix_record(pair, even),
                        even,
                        trim_even,
                    );
                    let b = self.input_mix_record_gain(
                        dump.input_mix_record(pair, odd),
                        odd,
                        trim_odd,
                    );
                    let level = a.max(b);
                    let balance = if a > b {
                        b / a - 1.0
                    } else if b > a {
                        1.0 - a / b
                    } else {
                        0.0
                    }
                    .clamp(-1.0, 1.0);
                    let level = serialize::linear_to_db(level);
                    for source in [even, odd] {
                        adoptions.push(InputMixAdoption {
                            input: source,
                            dest,
                            level,
                            pan: Some(balance),
                        });
                    }
                }
            }
        }
        adoptions
    }

    /// `InputMixAdopt`: store the values the inverse law solved and rebuild
    /// the derived Main row.
    fn input_mix_adopt_law(&mut self, adoptions: &[InputMixAdoption]) -> usize {
        let mut changed = 0;
        for adoption in adoptions {
            if self.set_input_mix_cell(
                adoption.input,
                adoption.dest,
                adoption.level,
                adoption.pan,
            ) {
                changed += 1;
            }
        }
        if changed > 0 {
            self.recompute_main_display();
            self.sync_main_cells();
        }
        changed
    }

    /// Queue one device operation, or run it at once outside an action.
    fn emit(&mut self, op: WriteOp) -> WriteOutcome {
        if let Some(action) = self.action.as_mut() {
            action.plan.push(op);
            action
                .op_keys
                .push(self.current_key.unwrap_or([0x00; 4]));
            WriteOutcome::Acked
        } else {
            let plan = WritePlan::from_ops(vec![op]);
            let outcome = self.device.submit(&plan).0;
            if outcome != WriteOutcome::Acked {
                log::warn!("device operation was not acknowledged: {outcome:?}");
            }
            outcome
        }
    }

    /// Start collecting one semantic write's operations and confirmations.
    fn begin_action(&mut self) -> Option<WriteAction> {
        self.action.replace(WriteAction::default())
    }

    /// Execute the collected operations and restore the previous collector.
    ///
    /// Every confirmation runs after the plan, so a path that returns early
    /// from a record cannot drop the write.
    fn finish_action(&mut self, previous: Option<WriteAction>) -> WriteOutcome {
        let action = self.action.take().unwrap_or_default();
        self.action = previous;
        let (outcome, failed) = self.device.submit(&action.plan);
        if let Some(index) = failed {
            if let Some(key) = action.op_keys.get(index) {
                if *key != [0x00; 4] {
                    self.last_load_failure = Some(*key);
                }
            }
        }
        for cell in &action.cells {
            self.reconcile_cell_from_device(cell.family, cell.index, cell.dest, outcome);
        }
        if action.derived {
            self.reconcile_cells();
        }
        self.last_action_outcome = outcome;
        outcome
    }

    /// Record one hardware cell to confirm after the plan executes.
    fn confirm_cell(
        &mut self,
        family: Family,
        index: usize,
        dest: usize,
        field: u8,
        number: f32,
    ) {
        self.mark_cell_pending(family, index, dest, field, number);
        if let Some(action) = self.action.as_mut() {
            action.cells.push(CellConfirm {
                family,
                index,
                dest,
            });
        }
    }

    /// Mark the write as changing the derived Main display row.
    fn confirm_derived(&mut self) {
        if let Some(action) = self.action.as_mut() {
            action.derived = true;
        } else {
            self.reconcile_cells();
        }
    }

    /// The model destination for one wire destination.
    fn model_destination(&self, dest: usize) -> Option<Destination> {
        if dest < HARDWARE_DESTINATION_BASE {
            return Some(Destination::Main);
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        profile
            .output_display_order
            .get(dest - HARDWARE_DESTINATION_BASE)
            .copied()
            .map(Destination::Output)
    }

    /// Turn the cell undo log into the typed change set of one Cell
    /// transaction.
    fn cell_change_set(
        &self,
        undo: &std::collections::BTreeMap<(u8, u8, u8), Option<CellValue>>,
    ) -> ChangeSet {
        let mut changes = ChangeSet::default();
        let profile = mixer_profile::for_device(self.device.as_device());
        for (key, before) in undo {
            let (block, source, dest) = *key;
            let Some(channel) = (match block {
                0 => mixer_projection::family_id(profile, Family::Input, source as usize),
                1 => mixer_projection::family_id(profile, Family::Playback, source as usize),
                _ => None,
            }) else {
                continue;
            };
            let Some(destination) = self.model_destination(dest as usize) else {
                continue;
            };
            let source = Source::Channel(channel);
            let after = self.cells.get(key).copied();
            let field_value = |cell: Option<CellValue>, field: FieldId| {
                let value = match field {
                    FieldId::CellLevel => cell?.level,
                    FieldId::CellPan => cell?.pan,
                    FieldId::CellFlags => cell?.flags,
                    _ => return None,
                };
                Some(FieldValue {
                    value: Value::Number(value),
                    meta: ValueMeta::default(),
                })
            };
            for field in [FieldId::CellLevel, FieldId::CellPan, FieldId::CellFlags] {
                let before_value = field_value(*before, field);
                let after_value = field_value(after, field);
                if before_value == after_value {
                    continue;
                }
                changes.insert(
                    Address::Cell {
                        source,
                        destination,
                        field,
                    },
                    Change {
                        before: before_value,
                        after: after_value,
                    },
                );
            }
        }
        changes
    }

    /// The typed change set between two committed mixer views.
    ///
    /// This is the transaction log for rows that still call their action
    /// body.  The Cell row keeps its narrower undo log; every other row
    /// validates the addresses it changed against the row's declarations.
    fn state_change_set(before: &MixerState, after: &MixerState) -> ChangeSet {
        let mut changes = ChangeSet::default();
        for (channel, state) in &after.channels {
            let previous = before.channels.get(channel);
            for (field, value) in &state.fields {
                let old = previous.and_then(|state| state.fields.get(field));
                if old != Some(value) {
                    changes.insert(
                        Address::Channel {
                            channel: *channel,
                            field: *field,
                        },
                        Change {
                            before: old.cloned(),
                            after: Some(value.clone()),
                        },
                    );
                }
            }
            if let Some(previous) = previous {
                for (field, value) in &previous.fields {
                    if !state.fields.contains_key(field) {
                        changes.insert(
                            Address::Channel {
                                channel: *channel,
                                field: *field,
                            },
                            Change {
                                before: Some(value.clone()),
                                after: None,
                            },
                        );
                    }
                }
            }
        }
        for channel in before.channels.keys() {
            if after.channels.contains_key(channel) {
                continue;
            }
            for (field, value) in &before.channels[channel].fields {
                changes.insert(
                    Address::Channel {
                        channel: *channel,
                        field: *field,
                    },
                    Change {
                        before: Some(value.clone()),
                        after: None,
                    },
                );
            }
        }
        for (key, cell) in &after.cells {
            let previous = before.cells.get(key);
            for (field, value) in [
                (FieldId::CellLevel, &cell.level),
                (FieldId::CellPan, &cell.pan),
                (FieldId::CellFlags, &cell.flags),
            ] {
                let old = previous.map(|cell| match field {
                    FieldId::CellLevel => &cell.level,
                    FieldId::CellPan => &cell.pan,
                    _ => &cell.flags,
                });
                if old != Some(value) {
                    changes.insert(
                        Address::Cell {
                            source: key.0,
                            destination: key.1,
                            field,
                        },
                        Change {
                            before: old.cloned(),
                            after: Some(value.clone()),
                        },
                    );
                }
            }
        }
        for key in before.cells.keys() {
            if after.cells.contains_key(key) {
                continue;
            }
            let cell = &before.cells[key];
            for (field, value) in [
                (FieldId::CellLevel, &cell.level),
                (FieldId::CellPan, &cell.pan),
                (FieldId::CellFlags, &cell.flags),
            ] {
                changes.insert(
                    Address::Cell {
                        source: key.0,
                        destination: key.1,
                        field,
                    },
                    Change {
                        before: Some(value.clone()),
                        after: None,
                    },
                );
            }
        }
        for (path, state) in &after.monitor.paths {
            let previous = before.monitor.paths.get(path);
            for (field, value) in &state.fields {
                let old = previous.and_then(|state| state.fields.get(field));
                if old != Some(value) {
                    changes.insert(
                        Address::Monitor { path: *path, field: *field },
                        Change {
                            before: old.cloned(),
                            after: Some(value.clone()),
                        },
                    );
                }
            }
        }
        let global_path = PathId {
            kind: crate::mixer_model::MonitorPath::Other,
            index: u16::MAX,
        };
        for path in before.monitor.paths.keys() {
            if after.monitor.paths.contains_key(path) {
                continue;
            }
            for (field, value) in &before.monitor.paths[path].fields {
                changes.insert(
                    Address::Monitor { path: *path, field: *field },
                    Change {
                        before: Some(value.clone()),
                        after: None,
                    },
                );
            }
        }
        for (field, value) in &after.monitor.global.fields {
            let old = before.monitor.global.fields.get(field);
            if old != Some(value) {
                changes.insert(
                    Address::Monitor {
                        path: global_path,
                        field: *field,
                    },
                    Change {
                        before: old.cloned(),
                        after: Some(value.clone()),
                    },
                );
            }
        }
        for (field, value) in &before.monitor.global.fields {
            if after.monitor.global.fields.contains_key(field) {
                continue;
            }
            changes.insert(
                Address::Monitor {
                    path: global_path,
                    field: *field,
                },
                Change {
                    before: Some(value.clone()),
                    after: None,
                },
            );
        }
        for (field, value) in &after.settings.fields {
            let old = before.settings.fields.get(field);
            if old != Some(value) {
                changes.insert(
                    Address::Setting { field: *field },
                    Change {
                        before: old.cloned(),
                        after: Some(value.clone()),
                    },
                );
            }
        }
        for (field, value) in &before.settings.fields {
            if after.settings.fields.contains_key(field) {
                continue;
            }
            changes.insert(
                Address::Setting { field: *field },
                Change {
                    before: Some(value.clone()),
                    after: None,
                },
            );
        }
        changes
    }

    /// Validate one transition's typed change set against its row and plan
    /// the semantic intents.
    fn finish_law_transition(&mut self, kind: TransitionKind, before: &MixerState) {
        let Ok(row) = resolve(kind, Direction::Any, LawContext::ANY) else {
            self.law_violations += 1;
            log::warn!("{kind:?} law row is missing");
            return;
        };
        let changes = Self::state_change_set(before, &self.state);
        if let Err(error) = changes.validate(row) {
            let undeclared: Vec<_> = changes
                .addresses()
                .filter(|address| {
                    !row.write_set.iter().any(|item| item == *address)
                        && !row
                            .laws
                            .iter()
                            .flat_map(|law| law.write_patterns)
                            .any(|pattern| pattern.contains(**address))
                })
                .copied()
                .collect();
            self.law_violations += 1;
            self.law_violation_details
                .push(format!("{kind:?}: {error:?} at {undeclared:?}"));
            log::warn!("{kind:?} transition wrote outside its row: {error:?}");
            return;
        }
        log::trace!("{kind:?} transition: {} changed address(es)", changes.len());
    }

    /// The wire destination of one model destination.
    fn wire_destination(&self, destination: &Destination) -> Option<usize> {
        match destination {
            Destination::Main => Some(0),
            Destination::Output(channel) => {
                let profile = mixer_profile::for_device(self.device.as_device());
                profile
                    .output_display_order
                    .iter()
                    .position(|candidate| candidate == channel)
                    .map(|position| HARDWARE_DESTINATION_BASE + position)
            }
        }
    }

    /// Copy one matrix cell from the leaf store into the authoritative model.
    /// The leaf store already carries the served display value, including the
    /// link/split offset, so no second conversion is applied here.
    fn sync_cell(&mut self, family: Family, index: usize, dest: usize) {
        let block = match family {
            Family::Input => serialize::BLOCK_SOURCE_INPUT,
            Family::Playback => serialize::BLOCK_SOURCE_PLAYBACK,
            Family::Output => return,
        };
        let count = match family {
            Family::Input => self.device.inputs().len(),
            Family::Playback => self.device.playbacks().len(),
            Family::Output => return,
        };
        if index >= count || dest < HARDWARE_DESTINATION_BASE {
            return;
        }
        let Some(cell) = self
            .cells
            .get(&(block, index as u8, dest as u8))
            .copied()
        else {
            return;
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(source) = mixer_projection::family_id(profile, family, index) else {
            return;
        };
        if !self.id_present(&source) {
            return;
        }
        let Some(destination) = self.model_destination(dest) else {
            return;
        };
        let key = (Source::Channel(source), destination);
        if self
            .state
            .cells
            .get(&key)
            .is_some_and(|existing| existing.level.meta.sync == Sync::Pending)
        {
            return;
        }
        let meta = ValueMeta::new(
            Authority::Device,
            Sync::InSync,
            Storage::Primary,
            Persistence::Snapshot,
        );
        let host_meta = ValueMeta::new(
            Authority::Host,
            Sync::InSync,
            Storage::Primary,
            Persistence::Snapshot,
        );
        self.state.cells.insert(
            key,
            CellState {
                level: FieldValue {
                    value: Value::Number(cell.level),
                    meta,
                },
                pan: FieldValue {
                    value: Value::Number(cell.pan),
                    meta,
                },
                flags: FieldValue {
                    value: Value::Flags(CellFlags::from_bits(cell.flags.max(0.0) as u32)),
                    meta: host_meta,
                },
            },
        );
    }

    /// Copy one derived Main display cell into the model.
    ///
    /// The Main row is a derived mirrored cache: it is recomputed from the
    /// working cell leaves and never written by a device step.  Serving it
    /// from the model keeps one read path for the whole matrix.
    fn sync_main_cell(&mut self, source_block: u8, source: usize) {
        let family = match source_block {
            serialize::BLOCK_SOURCE_INPUT => Family::Input,
            serialize::BLOCK_SOURCE_PLAYBACK => Family::Playback,
            _ => return,
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::family_id(profile, family, source) else {
            return;
        };
        if !self.id_present(&id) {
            return;
        }
        let cell = self.cell(source_block, source, 0);
        let meta = ValueMeta::new(
            Authority::Derived,
            Sync::InSync,
            Storage::MirroredCache,
            Persistence::Never,
        );
        self.state.cells.insert(
            (Source::Channel(id), Destination::Main),
            CellState {
                level: FieldValue {
                    value: Value::Number(cell.level),
                    meta,
                },
                pan: FieldValue {
                    value: Value::Number(cell.pan),
                    meta,
                },
                flags: FieldValue {
                    value: Value::Flags(CellFlags::from_bits(
                        cell.flags.max(0.0) as u32,
                    )),
                    meta,
                },
            },
        );
    }

    /// Copy every derived Main display cell into the model.
    fn sync_main_cells(&mut self) {
        for (block, source) in self.all_sources() {
            self.sync_main_cell(block, source);
        }
    }

    /// Rebuild the served input-mix cells from the working cell store.
    ///
    /// `refresh_state` rebuilds the model from the device scene; the scene
    /// does not carry the hardware-input sends the mixer mismatch adopted.
    /// Copying the working cells back keeps the adopted values in the saved
    /// document.
    pub(crate) fn resync_input_mix_state(&mut self) {
        let keys: Vec<(usize, usize)> = self
            .cells
            .keys()
            .filter(|(block, _, _)| *block == serialize::BLOCK_SOURCE_INPUT)
            .map(|(_, input, dest)| (*input as usize, *dest as usize))
            .collect();
        for (input, dest) in keys {
            self.sync_cell(Family::Input, input, dest);
        }
        self.recompute_main_display();
        self.sync_main_cells();
    }

    /// Mark one written cell `Pending` before its device plan executes.
    fn mark_cell_pending(
        &mut self,
        family: Family,
        index: usize,
        dest: usize,
        field: u8,
        number: f32,
    ) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(source) = mixer_projection::family_id(profile, family, index) else {
            return;
        };
        if !self.id_present(&source) {
            return;
        }
        let Some(destination) = self.model_destination(dest) else {
            return;
        };
        let Some(cell) = self
            .state
            .cells
            .get_mut(&(Source::Channel(source), destination))
        else {
            return;
        };
        let (slot, value) = match field {
            0 => (&mut cell.level, Value::Number(number)),
            1 => (&mut cell.pan, Value::Number(number)),
            _ => (
                &mut cell.flags,
                Value::Flags(CellFlags::from_bits(number.round().max(0.0) as u32)),
            ),
        };
        *slot = FieldValue {
            value,
            meta: ValueMeta::new(
                Authority::Device,
                Sync::Pending,
                Storage::Primary,
                Persistence::Snapshot,
            ),
        };
    }

    /// Confirm one written cell from the device read-back.
    ///
    /// The served cell leaf is the value the client wrote, including the
    /// link/split display offset; the device confirms the routing and gain.
    /// An acknowledged plan therefore keeps the written leaf `InSync`.  A
    /// failed step replaces it with the device value and marks it `Divergent`.
    fn reconcile_cell_from_device(
        &mut self,
        family: Family,
        index: usize,
        dest: usize,
        outcome: WriteOutcome,
    ) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(source) = mixer_projection::family_id(profile, family, index) else {
            return;
        };
        if !self.id_present(&source) {
            return;
        }
        let Some(destination) = self.model_destination(dest) else {
            return;
        };
        let key = (Source::Channel(source), destination);
        let Some(cell) = self.state.cells.get_mut(&key) else {
            return;
        };
        if outcome == WriteOutcome::Acked {
            cell.level.meta.sync = Sync::InSync;
            cell.pan.meta.sync = Sync::InSync;
            cell.flags.meta.sync = Sync::InSync;
            return;
        }
        let Some((level, pan, solo)) =
            mixer_projection::projected_cell(self.device.as_device(), profile, family, index, destination)
        else {
            cell.level.meta.sync = Sync::Unverifiable;
            cell.pan.meta.sync = Sync::Unverifiable;
            return;
        };
        cell.level.value = Value::Number(level);
        cell.level.meta.sync = Sync::Divergent;
        cell.pan.value = Value::Number(pan);
        cell.pan.meta.sync = Sync::Divergent;
        let bits = match cell.flags.value {
            Value::Flags(flags) => flags.bits(),
            _ => 0,
        };
        let bits = if solo {
            bits | CellFlags::SOLO
        } else {
            bits & !CellFlags::SOLO
        };
        cell.flags.value = Value::Flags(CellFlags::from_bits(bits));
        cell.flags.meta.sync = Sync::Divergent;
    }

    /// Update the model link leaf for both members of a channel pair.
    fn sync_link(&mut self, family: Family, index: usize, joined: bool) {
        self.sync_link_with(family, index, joined, Sync::InSync);
    }

    /// Update the model link leaf with an explicit reconciliation state.
    fn sync_link_with(&mut self, family: Family, index: usize, joined: bool, sync: Sync) {
        let base = index & !1;
        let profile = mixer_profile::for_device(self.device.as_device());
        let count = match family {
            Family::Input => self.device.inputs().len(),
            Family::Playback => self.device.playbacks().len(),
            Family::Output => self.device.outputs().len(),
        };
        let meta = ValueMeta::new(
            Authority::Device,
            sync,
            Storage::Primary,
            Persistence::Snapshot,
        );
        for channel in [base, base ^ 1] {
            if channel >= count {
                continue;
            }
            let id = match family {
                Family::Output => {
                    mixer_projection::output_id(self.device.as_device(), profile, channel)
                }
                _ => mixer_projection::family_id(profile, family, channel),
            };
            let Some(id) = id else {
                continue;
            };
            if !self.id_present(&id) {
                continue;
            }
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    FieldId::Link,
                    FieldValue {
                        value: Value::Bool(joined),
                        meta,
                    },
                );
        }
    }

    /// Record the link state of a monitor pair after an assignment.
    ///
    /// An assignment relinks a split pair.  The device is the ground truth;
    /// the model leaf and the load-path cache must follow it, or the served
    /// state keeps the pre-assignment split.
    fn confirm_monitor_link(&mut self, pair: Option<usize>) {
        let Some(pair) = pair else {
            return;
        };
        let joined = self.device.output_linked(pair);
        self.sync_link_with(Family::Output, pair * 2, joined, Sync::InSync);
        for side in 0..2 {
            self.link_leaves.insert(
                (serialize::BLOCK_SOURCE_OUTPUT, (pair * 2 + side) as u8),
                joined,
            );
        }
    }

    /// Normalize monitor output pairs to linked.
    ///
    /// A Main/Phones pair is linked by definition.  A saved split is stale
    /// host state; adopt the linked device pair and fold its two side cells
    /// before a comparison or a save.
    pub(crate) fn normalize_monitor_links(&mut self) {
        let pairs: Vec<usize> = (0..self.device.output_pair_count())
            .filter(|pair| self.is_monitor_output_pair(*pair))
            .collect();
        self.normalize_output_links(&pairs);
    }

    /// Force the given output pairs to the linked state.
    pub(crate) fn normalize_output_links(&mut self, pairs: &[usize]) {
        for &pair in pairs {
            if self.device.output_linked(pair) {
                continue;
            }
            let _ = self.device.submit_now(WriteOp::Link {
                family: Family::Output,
                pair,
                linked: true,
            });
            let source = pair * 2;
            self.link_leaves
                .insert((serialize::BLOCK_SOURCE_OUTPUT, source as u8), true);
            self.link_leaves
                .insert((serialize::BLOCK_SOURCE_OUTPUT, (source + 1) as u8), true);
            self.sync_link(Family::Output, source, true);
        }
        self.repair_linked_output_cells();
    }

    /// Copy every link leaf from the device into the model.
    fn reconcile_links(&mut self) {
        for (family, block, count) in [
            (
                Family::Input,
                serialize::BLOCK_SOURCE_INPUT,
                self.device.inputs().len(),
            ),
            (
                Family::Playback,
                serialize::BLOCK_SOURCE_PLAYBACK,
                self.device.playbacks().len(),
            ),
            (
                Family::Output,
                serialize::BLOCK_SOURCE_OUTPUT,
                self.device.outputs().len(),
            ),
        ] {
            for index in 0..count {
                let joined = self.source_linked(block, index);
                self.sync_link(family, index, joined);
            }
        }
    }

    /// Serve the model-owned link leaves over the serializer records.
    fn overlay_links(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for (family, block, count) in [
            (
                Family::Input,
                serialize::BLOCK_SOURCE_INPUT,
                self.device.inputs().len(),
            ),
            (
                Family::Playback,
                serialize::BLOCK_SOURCE_PLAYBACK,
                self.device.playbacks().len(),
            ),
            (
                Family::Output,
                serialize::BLOCK_SOURCE_OUTPUT,
                self.device.outputs().len(),
            ),
        ] {
            for index in 0..count {
                let id = match family {
                    Family::Output => {
                        mixer_projection::output_id(self.device.as_device(), profile, index)
                    }
                    _ => mixer_projection::family_id(profile, family, index),
                };
                let Some(id) = id else {
                    continue;
                };
                let Some(link) = self
                    .state
                    .channels
                    .get(&id)
                    .and_then(|channel| channel.fields.get(&FieldId::Link))
                else {
                    continue;
                };
                if link.meta.sync != Sync::InSync {
                    continue;
                }
                let linked = self.source_linked(block, index);
                if index % 2 == 1 && linked {
                    continue;
                }
                let Value::Bool(on) = link.value else {
                    continue;
                };
                let wire = if family == Family::Output {
                    let order = self.device.output_display_order();
                    (internal_to_display(&order, index / 2) * 2 + index % 2) as u8
                } else {
                    index as u8
                };
                let key = crate::state_map::channel_key(block, wire, 0x0000, 0);
                let value = f32_value(if on { 1.0 } else { 0.0 });
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = value;
                } else {
                    records.push((key, value));
                }
            }
        }
    }

    /// Serve the fader property-2 group mask of every displayed output.
    ///
    /// The mask is the stored leaf plus the host group model: bits 12..15
    /// are the stored Fader Groups and bit 16 is the enabled free group.
    /// The Remote colours and gangs the channel from this record.
    fn overlay_fader_masks(&self, records: &mut Vec<Record>) {
        let order = self.device.output_display_order();
        for index in 0..self.device.outputs().len() {
            let linked = self.device.output_linked(index / 2);
            if index % 2 == 1 && linked {
                continue;
            }
            let wire = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
            let key = crate::state_map::fader_key(wire, 2);
            let value = f32_value(self.output_fader_mask(index) as f32);
            if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                record.1 = value;
            } else {
                records.push((key, value));
            }
        }
    }

    /// Serve the group enable flags from the host group store.
    fn overlay_group_flags(&self, records: &mut Vec<Record>) {
        for (property, value) in self.groups.block3_records() {
            let key = serialize::block3_key(property);
            let value = f32_value(value);
            if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                record.1 = value;
            } else {
                records.push((key, value));
            }
        }
    }

    /// Copy every matrix cell from the leaf store into the model.  Called
    /// after a device poll so a reset, a load or a client write is reflected.
    fn reconcile_cells(&mut self) {
        let outputs = self.device.outputs().len();
        for (family, count) in [
            (Family::Input, self.device.inputs().len()),
            (Family::Playback, self.device.playbacks().len()),
        ] {
            for index in 0..count {
                for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                    self.sync_cell(family, index, dest);
                }
            }
        }
    }

    /// Serve the model-owned matrix cells over the legacy leaf store.
    fn overlay_cells(&self, records: &mut Vec<Record>) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for ((source, destination), cell) in &self.state.cells {
            let Source::Channel(channel) = source else {
                continue;
            };
            let (block, count) = match channel.family {
                Family::Input => (serialize::BLOCK_SOURCE_INPUT, self.device.inputs().len()),
                Family::Playback => (
                    serialize::BLOCK_SOURCE_PLAYBACK,
                    self.device.playbacks().len(),
                ),
                Family::Output => continue,
            };
            if cell.level.meta.sync != Sync::InSync {
                continue;
            }
            let Some(index) = (0..count).find(|&index| {
                mixer_projection::family_id(profile, channel.family, index) == Some(*channel)
            }) else {
                continue;
            };
            let Some(dest) = self.wire_destination(destination) else {
                continue;
            };
            if dest < HARDWARE_DESTINATION_BASE
                && self.displayed_channel(block, index).is_none()
            {
                // The Main row is served for displayed sources only.
                continue;
            }
            if !self.cell_displayed(block, index, dest) {
                continue;
            }
            let Value::Number(level) = cell.level.value else {
                continue;
            };
            let Value::Number(pan) = cell.pan.value else {
                continue;
            };
            let Value::Flags(flags) = cell.flags.value else {
                continue;
            };
            for (field, value) in [
                (0u8, level),
                (1u8, pan),
                (2u8, (flags.bits() | self.model_group_mask(*channel)) as f32),
            ] {
                let key =
                    crate::state_map::cell_key(index as u8, dest as u8, field, block);
                if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                    record.1 = f32_value(value);
                } else {
                    records.push((key, f32_value(value)));
                }
            }
        }
    }

    /// Seed the cell store from the device model.  The initial state is the
    /// serializer's projection of the device matrix; after this point the
    /// store is authoritative and the matrix is only a hardware mirror.
    fn seed_cells(&mut self) {
        // The host constructor runs `reset_mix(model, 5, 2)`, whose matrix
        // clear leaves every hardware cell at -300 / 0 / 0 before the
        // straight-playback routing writes the routed cells.
        let hardware = self.device.outputs().len();
        for (block, source) in self.all_sources() {
            for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + hardware {
                self.cells.insert(
                    (block, source as u8, dest as u8),
                    CellValue {
                        level: -300.0,
                        pan: 0.0,
                        flags: 0.0,
                        materialised: false,
                    },
                );
            }
        }
        let records = if self.seed_import_cells {
            decode_records(&serialize::serialize(self.device.as_device()))
        } else {
            Vec::new()
        };
        for (key, value) in records {
            let Some(block) = crate::state_map::cell_source_block(&key) else {
                continue;
            };
            let field = key[0];
            if field > 2 {
                continue;
            }
            let entry = self
                .cells
                .entry((block, key[2], key[1]))
                .or_default();
            match field {
                0 => entry.level = value_f32(&value),
                1 => entry.pan = value_f32(&value),
                2 => entry.flags = value_f32(&value),
                _ => {}
            }
            entry.materialised = true;
        }
        // The serializer serves the projected Main display row.  A source
        // whose projection leaves row 0 unknown (the Listen input) keeps the
        // factory display: hardware inputs at -65 dB, playbacks at 0 dB.
        for (block, source) in self.all_sources() {
            let key = (block, source as u8, 0);
            if self.cells.contains_key(&key) {
                continue;
            }
            let level = Self::main_default(block, 0);
            let materialised = self.cell_displayed(block, source, 0);
            self.cells.insert(
                key,
                CellValue {
                    level,
                    pan: 0.0,
                    flags: 0.0,
                    materialised,
                },
            );
        }
        for (block, source) in self.all_sources() {
            let linked = self.source_linked(block, source);
            self.link_leaves.insert((block, source as u8), linked);
        }
        self.sync_main_cells();
    }

    /// The value of one Main bus cell.
    fn main_cell(&self, source_block: u8, source: u8, field: u8) -> f32 {
        let cell = self.cell(source_block, source as usize, 0);
        match field {
            0 => cell.level,
            1 => cell.pan,
            _ => cell.flags,
        }
    }

    /// Set one Main bus cell.
    fn set_main_cell(&mut self, source_block: u8, source: u8, field: u8, value: f32) {
        let cell = self.cell_mut(source_block, source as usize, 0);
        match field {
            0 => cell.level = value,
            1 => cell.pan = value,
            2 => cell.flags = value,
            _ => {}
        }
        cell.materialised = true;
        self.sync_main_cell(source_block, source as usize);
    }

    /// Set one Main bus cell without returning it in this write's delta.
    fn set_main_cell_silent(&mut self, source_block: u8, source: u8, field: u8, value: f32) {
        self.suppress_delta.insert(crate::state_map::cell_key(
            source,
            0,
            field,
            source_block,
        ));
        self.set_main_cell(source_block, source, field, value);
    }

    /// Apply a Main fader delta to every routed destination of the source.
    fn apply_main_delta(&mut self, channel: ChannelId, delta: f32) {
        if delta == 0.0 {
            return;
        }
        let (block, source) = match channel {
            ChannelId::Input(index) => (serialize::BLOCK_SOURCE_INPUT, index),
            ChannelId::Playback(index) => (serialize::BLOCK_SOURCE_PLAYBACK, index),
            ChannelId::Output(_) => return,
        };
        let linked = match channel {
            ChannelId::Input(index) => self.device.input_pair_linked(index / 2),
            ChannelId::Playback(index) => self.device.playback_linked(index / 2),
            ChannelId::Output(_) => false,
        };
        // A Main fader write is a master write over the routed sends.  The
        // source frame is the cell store, not the device volume array: a link
        // transition can create cells that the device path never wrote.
        let outputs = self.device.outputs().len();
        let pairs: Vec<usize> = self.device.routed_pairs_for(channel);
        for pair in pairs {
            let Ok(volume) = self.device.volume(channel, pair) else {
                continue;
            };
            let level = serialize::linear_to_db(volume) + delta;
            if level <= -300.0 {
                self.emit(WriteOp::PairVolume {
                    channel,
                    pair,
                    gain: 0.0,
                });
            } else {
                self.emit(WriteOp::PairVolume {
                    channel,
                    pair,
                    gain: db_to_linear(level).clamp(0.0, 2.0),
                });
            }
        }
        let sources: Vec<usize> = if linked {
            vec![source & !1, source | 1]
        } else {
            vec![source]
        };
        for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
            // The fan-out loop skips the hidden odd row of a linked output
            // pair (model_setter 0x14001ecb5..0x14001ecec).
            if !self.destination_displayed(dest) {
                continue;
            }
            for &src in &sources {
                let cell = self.cell(block, src, dest);
                if cell.level <= -200.0 {
                    continue;
                }
                let materialised = self.cell_displayed(block, src, dest);
                let cell = self.cell_mut(block, src, dest);
                cell.level = (cell.level + delta).max(-300.0);
                cell.materialised = materialised;
            }
        }
    }

    /// Move the Main bus display of every mono source routed to an output
    /// pair when that pair is split or re-linked.  A linked destination
    /// shows the source fader; a split destination shows the equal-power
    /// panned level, so the displayed level drops by the pan law and rises
    /// again on re-link.  The matrix itself is handled by the cell model.
    fn move_split_main_display(&mut self, pair: usize, split: bool) {
        let offset = |pan: i8| {
            let theta = (pan.clamp(-100, 100) as f32 / 100.0 + 1.0) * std::f32::consts::FRAC_PI_4;
            20.0 * theta.cos().max(theta.sin()).max(f32::MIN_POSITIVE).log10()
        };
        let mut moves = Vec::new();
        for (index, channel) in self.device.inputs().iter().enumerate() {
            if self.device.input_pair_linked(index / 2) {
                continue;
            }
            if self
                .device
                .volume(ChannelId::Input(index), pair)
                .unwrap_or(0.0)
                <= 0.0
            {
                continue;
            }
            let pan = channel.pans.get(pair).copied().unwrap_or(0);
            moves.push((serialize::BLOCK_SOURCE_INPUT, index, offset(pan)));
        }
        for (index, channel) in self.device.playbacks().iter().enumerate() {
            if self.device.playback_linked(index / 2) {
                continue;
            }
            if self
                .device
                .volume(ChannelId::Playback(index), pair)
                .unwrap_or(0.0)
                <= 0.0
            {
                continue;
            }
            let pan = channel.pans.get(pair).copied().unwrap_or(0);
            moves.push((serialize::BLOCK_SOURCE_PLAYBACK, index, offset(pan)));
        }
        for (source_block, source, offset) in moves {
            let change = if split { offset } else { -offset };
            let level = self.main_cell(source_block, source as u8, 0);
            self.set_main_cell(source_block, source as u8, 0, level + change);
            // The Main pan follows the source's pan in the pair: centred on
            // the split, the folded balance on re-link.
            let channel = if source_block == serialize::BLOCK_SOURCE_INPUT {
                ChannelId::Input(source)
            } else {
                ChannelId::Playback(source)
            };
            let pan = if split {
                0.0
            } else {
                self.device
                    .pan(channel, pair)
                    .map(|pan| pan as f32 / 100.0)
                    .unwrap_or(0.0)
            };
            self.set_main_cell(source_block, source as u8, 1, pan);
        }
    }

    /// Apply a Main pan write as a delta shift over the routed sends.
    ///
    /// Every routed send shifts by the difference between the written pan
    /// and the old display pan.  The display is then re-derived as the mean
    /// of the shifted cells.  Verified against the reference: a write of
    /// 1.0 from a display of 0.0 produces a display of 0.889 because the
    /// shifted cells clamp and only the contributing cells count.
    fn apply_main_pan(&mut self, channel: ChannelId, delta: f32) {
        let (block, source) = match channel {
            ChannelId::Input(index) => (serialize::BLOCK_SOURCE_INPUT, index),
            ChannelId::Playback(index) => (serialize::BLOCK_SOURCE_PLAYBACK, index),
            ChannelId::Output(_) => return,
        };
        let linked = self.source_linked(block, source);
        let sources: Vec<usize> = if linked {
            vec![source & !1, source | 1]
        } else {
            vec![source]
        };
        // The routed sends live in the cell store.  A link transition can
        // create a route that the device volume array does not carry, so the
        // destination set comes from the cells.
        let destinations = self.routed_destinations(block, source);
        for dest in destinations {
            // The fan-out loop skips the hidden odd row of a linked output
            // pair.
            if !self.destination_displayed(dest) {
                continue;
            }
            let internal = display_to_internal(self.device.as_device(), dest - HARDWARE_DESTINATION_BASE);
            let pair = internal / 2;
            for &src in &sources {
                let materialised = self.cell_displayed(block, src, dest);
                let cell = self.cell_mut(block, src, dest);
                cell.pan = (cell.pan + delta).clamp(-1.0, 1.0);
                cell.materialised = materialised;
            }
            if self.device.output_linked(pair) {
                let pan = self.cell(block, source, dest).pan;
                let balance = (pan * 100.0).round().clamp(-100.0, 100.0) as i8;
                for &src in &sources {
                    let target = if block == serialize::BLOCK_SOURCE_INPUT {
                        ChannelId::Input(src)
                    } else {
                        ChannelId::Playback(src)
                    };
                    self.emit(WriteOp::PairPan {
                        channel: target,
                        pair,
                        pan: balance,
                    });
                }
            }
        }
    }

    /// The hardware destinations one source is routed to, from the cell
    /// store.  A level above the -200 dB scan floor is a route.
    fn routed_destinations(&self, block: u8, source: usize) -> Vec<usize> {
        let outputs = self.device.outputs().len();
        (HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs)
            .filter(|dest| self.cell(block, source, *dest).level > -200.0)
            .collect()
    }

    /// Whether one source has any routed hardware send.
    fn source_is_routed(&self, block: u8, source: usize) -> bool {
        let outputs = self.device.outputs().len();
        (HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs)
            .any(|dest| self.cell(block, source, dest).level > -200.0)
    }

    /// Send one Main bus source to the output pair assigned as Main Out.
    fn apply_main_source(&mut self, source_block: u8, source: usize) {
        let Some(pair) = self.device.settings().main_out else {
            return;
        };
        let gain =
            db_to_linear(self.main_cell(source_block, source as u8, 0)).clamp(0.0, 2.0);
        let blocks = self.device.matrix_blocks_for_pair(pair);
        let channel = if source_block == serialize::BLOCK_SOURCE_INPUT {
            ChannelId::Input(source)
        } else {
            ChannelId::Playback(source)
        };
        let mut channels = vec![channel];
        let linked = match channel {
            ChannelId::Input(i) => self.device.input_pair_linked(i / 2),
            ChannelId::Playback(i) => self.device.playback_linked(i / 2),
            ChannelId::Output(_) => false,
        };
        if linked {
            channels = match channel {
                ChannelId::Input(i) => vec![ChannelId::Input(i & !1), ChannelId::Input(i | 1)],
                ChannelId::Playback(i) => {
                    vec![ChannelId::Playback(i & !1), ChannelId::Playback(i | 1)]
                }
                ChannelId::Output(_) => channels,
            };
        }
        for channel in channels {
            for &block in &blocks {
                self.emit(WriteOp::MatrixCoefficient {
                    channel,
                    block,
                    gain,
                });
            }
        }
    }

    /// Apply the Main transition through its compiled law row.
    fn apply_main_to_device(&mut self) {
        let Some(order) =
            compiled_law_order(TransitionKind::Main, Direction::Any, LawContext::ANY)
        else {
            return;
        };
        let before = self.state.clone();
        for law in order {
            match law {
                LawId::MainScan => self.recompute_main_display(),
                LawId::MainMirror => self.sync_main_cells(),
                LawId::MainSend => self.apply_main_to_device_inner(),
                other => log::warn!("Main row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Main, &before);
    }

    /// Send every Main bus level to the output pair assigned as Main Out.
    fn apply_main_to_device_inner(&mut self) {
        for (source_block, source) in serialize::cell_sources(self.device.as_device()) {
            self.apply_main_source(source_block, source);
        }
    }

    /// Rebuild the Main display for one source with the shared projection
    /// law. The cell store supplies the level and pan; the device supplies
    /// the scan set, the link state and the No Trim gate.
    ///
    /// `cell_helper_a` reads the cell level leaf directly.  A split
    /// destination stores the +6.02 dB pair-sum offset in that leaf, so the
    /// display includes it; there is no second normalisation.
    /// The `cell_helper_a` scan result for one source over the stored
    /// cells, without writing it.
    fn main_display_value(
        &self,
        source_block: u8,
        source: usize,
        source_linked_override: Option<bool>,
    ) -> Option<(f32, f32)> {
        self.main_display_value_forced(source_block, source, source_linked_override, None)
    }

    fn main_display_value_forced(
        &self,
        source_block: u8,
        source: usize,
        source_linked_override: Option<bool>,
        force_linked_pair: Option<usize>,
    ) -> Option<(f32, f32)> {
        let family = match source_block {
            serialize::BLOCK_SOURCE_INPUT => Family::Input,
            serialize::BLOCK_SOURCE_PLAYBACK => Family::Playback,
            _ => return None,
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let cells = &self.cells;
        mixer_projection::main_display(
            self.device.as_device(),
            profile,
            family,
            source,
            source_linked_override,
            force_linked_pair,
            |destination| {
                let dest = destination_wire_dest(profile, destination)?;
                let cell = cells.get(&(source_block, source as u8, dest as u8))?;
                Some((cell.level, cell.pan))
            },
        )
    }

    fn recompute_main_source(&mut self, source_block: u8, source: usize) {
        self.recompute_main_source_forced(source_block, source, None);
    }

    fn recompute_main_source_forced(
        &mut self,
        source_block: u8,
        source: usize,
        force_linked_pair: Option<usize>,
    ) {
        let Some((level, pan)) =
            self.main_display_value_forced(source_block, source, None, force_linked_pair)
        else {
            return;
        };
        // cell_helper_a writes both Main leaves with the silent variant: the
        // served state changes, the action delta does not carry them.
        self.set_main_cell_silent(source_block, source as u8, 0, level);
        self.set_main_cell_silent(source_block, source as u8, 1, pan);
    }

    /// Rebuild the Main display for one written source pair.  A group-0/1
    /// link write runs cell_helper_a for the written pair only.
    fn recompute_main_pair(&mut self, block: u8, base: usize) {
        let count = if block == serialize::BLOCK_SOURCE_INPUT {
            self.device.inputs().len()
        } else {
            self.device.playbacks().len()
        };
        for source in base..=(base + 1).min(count.saturating_sub(1)) {
            if source >= count {
                continue;
            }
            self.recompute_main_source(block, source);
        }
    }

    /// Rebuild the Main display for a source-pair link write.
    ///
    /// The reference runs `cell_helper_a` for the even member, then for the
    /// odd member; each call mirrors its result to the partner row while the
    /// pair still reads linked.  On a split the even member's link leaf is
    /// updated first only when the even member was written: a split written
    /// through the odd member therefore leaves both Main rows holding the
    /// odd member's scan, because the second call mirrors over the first.
    /// Verified against the reference for odd-member splits of an input
    /// pair (both rows floored when the odd scan finds no contributor, and
    /// both rows equal to the odd scan when it does) and of a playback
    /// pair; a split through the even member recomputes each member.
    fn recompute_main_pair_link(&mut self, block: u8, source: usize, joined: bool) {
        let base = source & !1;
        if joined || source % 2 == 0 {
            self.recompute_main_pair(block, base);
            return;
        }
        let count = if block == serialize::BLOCK_SOURCE_INPUT {
            self.device.inputs().len()
        } else {
            self.device.playbacks().len()
        };
        if base + 1 >= count {
            self.recompute_main_pair(block, base);
            return;
        }
        // The scan runs while the even member's link leaf still reads
        // linked, so pan hits count at every destination row.
        match self.main_display_value(block, base + 1, Some(true)) {
            Some((level, pan)) => {
                for member in [base, base + 1] {
                    self.set_main_cell_silent(block, member as u8, 0, level);
                    self.set_main_cell_silent(block, member as u8, 1, pan);
                }
            }
            // The odd member is the listen channel: its scan is skipped, so
            // the even member's scan (mirrored while the pair still reads
            // linked) stands for both rows.
            None => {
                self.recompute_main_source(block, base);
                if let Some((level, pan)) = self.main_display_value(block, base, Some(true)) {
                    self.set_main_cell_silent(block, (base + 1) as u8, 0, level);
                    self.set_main_cell_silent(block, (base + 1) as u8, 1, pan);
                }
            }
        }
    }

    /// Rebuild the Main display for every source.
    fn recompute_main_display(&mut self) {
        for (source_block, source) in self.all_sources() {
            self.recompute_main_source(source_block, source);
        }
    }

    /// Copy one source member's cells to its pair partner at every
    /// hardware destination (the join mirror direction).
    fn mirror_pair_cells(&mut self, block: u8, from: usize, to: usize) {
        let outputs = self.device.outputs().len();
        for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
            let cell = self.cell(block, from, dest);
            self.set_cell(block, to, dest, cell.level, cell.pan, cell.flags);
        }
    }

    /// The pair mirror `FUN_140009d10(model, 1)`: for every linked source
    /// pair, copy the even source's level, pan and flags cells to the odd
    /// source at every served destination row.  A served row is an even
    /// destination row, or any row of a split destination pair.
    fn mirror_linked_source_cells(&mut self) {
        let outputs = self.device.outputs().len();
        let order = self.device.output_display_order();
        for (block, source) in self.all_sources() {
            if source % 2 != 0 || !self.source_linked(block, source) {
                continue;
            }
            for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                let offset = dest - HARDWARE_DESTINATION_BASE;
                let display_pair = offset / 2;
                let side = offset % 2;
                let internal = order.get(display_pair).copied().unwrap_or(display_pair);
                if side == 1 && self.device.output_linked(internal) {
                    continue;
                }
                let even = self.cell(block, source, dest);
                self.set_cell(
                    block,
                    source + 1,
                    dest,
                    even.level,
                    even.pan,
                    even.flags,
                );
            }
        }
    }

    /// Set every Main bus level, keeping pan and flags untouched.
    fn set_all_main_levels(&mut self, inputs: f32, playbacks: f32) {
        for (source_block, source) in serialize::cell_sources(self.device.as_device()) {
            let level = if source_block == serialize::BLOCK_SOURCE_INPUT {
                inputs
            } else {
                playbacks
            };
            self.set_main_cell(source_block, source as u8, 0, level);
        }
    }

    /// Clear every Main bus cell: level off, pan centre, flags zero.
    fn clear_main(&mut self) {
        for (source_block, source) in serialize::cell_sources(self.device.as_device()) {
            self.set_main_cell(source_block, source as u8, 0, -300.0);
            self.set_main_cell(source_block, source as u8, 1, 0.0);
            self.set_main_cell(source_block, source as u8, 2, 0.0);
        }
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    const JOURNAL_CAP: usize = 50;

    fn journal_push_now(&mut self) {
        if self.journal_suppressed {
            return;
        }
        let snapshot = self.persist_live_state();
        self.undo_stack.push_back(snapshot);
        while self.undo_stack.len() > Self::JOURNAL_CAP {
            self.undo_stack.pop_front();
        }
        self.redo_stack.clear();
    }

    fn journal_finish_entry(&mut self, entry: Option<Vec<u8>>) {
        if let Some(entry) = entry {
            self.undo_stack.push_back(entry);
            while self.undo_stack.len() > Self::JOURNAL_CAP {
                self.undo_stack.pop_front();
            }
            self.redo_stack.clear();
        }
    }

    fn journal_undo_inner(&mut self) -> Result<Vec<Record>, String> {
        let Some(entry) = self.undo_stack.pop_back() else {
            return Err("nothing to undo".into());
        };
        let current = self.persist_live_state();
        self.redo_stack.push(current);
        self.journal_suppressed = true;
        let result = self.load_live_state_seeded(&entry, None);
        self.journal_suppressed = false;
        result
    }

    fn journal_redo_inner(&mut self) -> Result<Vec<Record>, String> {
        let Some(entry) = self.redo_stack.pop() else {
            return Err("nothing to redo".into());
        };
        let current = self.persist_live_state();
        self.undo_stack.push_back(current);
        self.journal_suppressed = true;
        let result = self.load_live_state_seeded(&entry, None);
        self.journal_suppressed = false;
        result
    }

    fn blob_diff_since(
        &self,
        before: &std::collections::BTreeMap<[u8; 4], [u8; 4]>,
    ) -> Vec<Record> {
        let mut current: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        current.remove(&SEQUENCE_KEY);
        current.remove(&SESSION_ID_KEY);
        current
            .iter()
            .filter(|(key, value)| before.get(*key) != Some(*value))
            .filter(|(key, _)| !is_static_status_record(key))
            .map(|(key, value)| (*key, *value))
            .collect()
    }
}

impl<D: RmeDevice + Send> Backend for CoreBackend<D> {
    fn journal_begin(&mut self, origin: u64, gesture: Option<u64>) {
        if self.journal_suppressed {
            return;
        }
        match gesture {
            Some(g) if self.journal_gesture == Some((origin, g)) => {}
            Some(g) => {
                self.journal_gesture = Some((origin, g));
                self.journal_pending = Some(self.persist_live_state());
            }
            None => {
                self.journal_gesture = None;
                self.journal_pending = Some(self.persist_live_state());
            }
        }
    }

    fn journal_close_gesture(&mut self) {
        self.journal_gesture = None;
        self.journal_pending = None;
    }

    fn undo_journal(&mut self) -> Result<Vec<Record>, String> {
        self.journal_undo_inner()
    }

    fn redo_journal(&mut self) -> Result<Vec<Record>, String> {
        self.journal_redo_inner()
    }

    fn surround_flags(&self) -> (bool, bool) {
        (self.surround_51, self.surround_71)
    }

    fn set_surround(&mut self, which: u8, on: bool) {
        match which {
            51 => self.surround_51 = on,
            71 => self.surround_71 = on,
            _ => {}
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn group_flags(&self) -> [(bool, bool, bool); 4] {
        std::array::from_fn(|slot| {
            (
                self.groups.flag(crate::groups::GroupKind::Mute, slot),
                self.groups.flag(crate::groups::GroupKind::Solo, slot),
                self.groups.flag(crate::groups::GroupKind::Fader, slot),
            )
        })
    }

    fn active_snapshot(&self) -> u8 {
        self.snapshot_current as u8
    }

    fn group_set_members(
        &mut self,
        kind: &str,
        slot: u8,
        members: &[(u8, u16)],
    ) -> Result<Vec<Record>, String> {
        let kind = match kind {
            "mute" => crate::groups::GroupKind::Mute,
            "solo" => crate::groups::GroupKind::Solo,
            "fader" => crate::groups::GroupKind::Fader,
            other => return Err(format!("unknown group kind {other}")),
        };
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let set: std::collections::BTreeSet<crate::mixer_model::ChannelId> = members
            .iter()
            .filter_map(|(family, index)| {
                let index = *index as usize;
                match family {
                    0 => mixer_projection::family_id(profile, crate::mixer_model::Family::Input, index),
                    1 => mixer_projection::family_id(profile, crate::mixer_model::Family::Playback, index),
                    2 => mixer_projection::output_id(self.device.as_device(), profile, index),
                    _ => None,
                }
            })
            .collect();
        if !self.set_group_members(kind, slot as usize, set) {
            return Err("group membership law refused".into());
        }
        let changed = self.blob_diff_since(&before);
        if !changed.is_empty() {
            self.journal_finish_entry(entry);
        }
        Ok(changed)
    }

    fn set_global_fader_group(
        &mut self,
        members: &[(u8, u16)],
        on: bool,
    ) -> Result<Vec<Record>, String> {
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let set: std::collections::BTreeSet<crate::mixer_model::ChannelId> = members
            .iter()
            .filter_map(|(family, index)| {
                let index = *index as usize;
                match family {
                    0 => mixer_projection::family_id(profile, crate::mixer_model::Family::Input, index),
                    1 => mixer_projection::family_id(profile, crate::mixer_model::Family::Playback, index),
                    2 => mixer_projection::output_id(self.device.as_device(), profile, index),
                    _ => None,
                }
            })
            .collect();
        self.groups.set_global_members(set.clone());
        self.groups.set_global_enabled(on && !set.is_empty());
        let changed = self.blob_diff_since(&before);
        if !changed.is_empty() {
            self.journal_finish_entry(entry);
        }
        Ok(changed)
    }

    fn layout_store_with_hide(
        &mut self,
        slot: u8,
        hidden: &[(u8, u16)],
    ) -> Result<Vec<Record>, String> {
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        let profile = mixer_profile::for_device(self.device.as_device());
        let hidden_set: std::collections::BTreeSet<(u8, u16)> =
            hidden.iter().copied().collect();
        let mut hides: Vec<(crate::mixer_model::ChannelId, f32)> = Vec::new();
        for index in 0..self.device.inputs().len() {
            if let Some(id) = mixer_projection::family_id(profile, crate::mixer_model::Family::Input, index) {
                hides.push((id, if hidden_set.contains(&(0, index as u16)) { 1.0 } else { -1.0 }));
            }
        }
        for index in 0..self.device.playbacks().len() {
            if let Some(id) = mixer_projection::family_id(profile, crate::mixer_model::Family::Playback, index) {
                hides.push((id, if hidden_set.contains(&(1, index as u16)) { 1.0 } else { -1.0 }));
            }
        }
        for index in 0..self.device.outputs().len() {
            if let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) {
                hides.push((id, if hidden_set.contains(&(2, index as u16)) { 1.0 } else { -1.0 }));
            }
        }
        for (id, v) in hides {
            self.state
                .channels
                .entry(id)
                .or_default()
                .fields
                .insert(
                    crate::mixer_model::FieldId::HideState,
                    crate::mixer_model::FieldValue {
                        value: crate::mixer_model::Value::Number(v),
                        meta: Default::default(),
                    },
                );
        }
        if !self.store_layout((slot as f32) + 1.0) {
            return Err("layout store refused".into());
        }
        let changed = self.blob_diff_since(&before);
        if !changed.is_empty() {
            self.journal_finish_entry(entry);
        }
        Ok(changed)
    }

    fn set_trim_value(
        &mut self,
        block: u8,
        index: usize,
        db: f32,
    ) -> Result<Vec<Record>, String> {
        let profile = mixer_profile::for_device(self.device.as_device());
        let (id, channel) = match block {
            0 => (
                mixer_projection::family_id(profile, crate::mixer_model::Family::Input, index),
                ChannelId::Input(index),
            ),
            1 => (
                mixer_projection::family_id(profile, crate::mixer_model::Family::Playback, index),
                ChannelId::Playback(index),
            ),
            2 => (
                mixer_projection::output_id(self.device.as_device(), profile, index),
                ChannelId::Output(index),
            ),
            _ => return Err(format!("trim block {block} out of range")),
        };
        let Some(id) = id else {
            return Err("trim channel is not present".into());
        };
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        self.state
            .channels
            .entry(id)
            .or_default()
            .fields
            .insert(
                crate::mixer_model::FieldId::ChannelTrim,
                crate::mixer_model::FieldValue {
                    value: crate::mixer_model::Value::Number(db),
                    meta: Default::default(),
                },
            );
        self.device
            .submit_now(WriteOp::Trim { channel, db })
            .map_err(|e| e.to_string())?;
        let changed = self.blob_diff_since(&before);
        if !changed.is_empty() {
            self.journal_finish_entry(entry);
        }
        Ok(changed)
    }

    fn set_recall_amount(&mut self, db: f32) -> Result<Vec<Record>, String> {
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        self.device.settings_mut().recall_db = db;
        let changed = self.blob_diff_since(&before);
        if !changed.is_empty() {
            self.journal_finish_entry(entry);
        }
        Ok(changed)
    }

    fn set_reset_balance_pan(&mut self, on: bool) {
        self.device.settings_mut().reset_balance_pan = on;
    }

    fn device_present(&self) -> bool {
        self.device.is_connected()
    }

    fn capture_pre_connect(
        &mut self,
    ) -> Result<Option<(HashMap<u16, u16>, bool)>, String> {
        if !self
            .device
            .begin_connect_capture()
            .map_err(|error| error.to_string())?
        {
            return Ok(None);
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        while self.device.connect_capture_pending() {
            self.device
                .poll_events()
                .map_err(|error| error.to_string())?;
            if Instant::now() >= deadline {
                return Err("the unit's pre-connect state dump timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let words = self.device.connect_capture_words();
        let complete = words.len() > 1500 && words.contains_key(&0x3d46);
        Ok(Some((words, complete)))
    }

    fn audio_snapshot(&self) -> Option<serde_json::Value> {
        Some(audio_snapshot(self.device.as_device()))
    }

    fn apply_audio(
        &mut self,
        change: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if let Some(value) = change.get("clock_source").and_then(|v| v.as_str()) {
            self.device.submit_now(WriteOp::ClockSource(value.to_string()))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("sample_rate").and_then(|v| v.as_u64()) {
            // The device rate is written only while the clock is internal and
            // no host stream or external owner holds the PCM.  A running
            // graph or an external owner is the rate authority.
            if self.device.settings().clock_source != "Internal" {
                return Err(
                    "the device clock is external; the rate follows the external input".into(),
                );
            }
            let owner_name = self
                .device
                .card_id()
                .as_deref()
                .and_then(pw_clock::card_pcm_status)
                .and_then(|status| status.owner_pid)
                .and_then(pw_clock::process_comm);
            let owner = PcmOwner::from_comm(owner_name.as_deref());
            if !matches!(owner, PcmOwner::Idle) {
                let label = match owner {
                    PcmOwner::PipeWire => "PipeWire".to_string(),
                    PcmOwner::Jack => "JACK".to_string(),
                    PcmOwner::DirectAlsa => {
                        owner_name.unwrap_or_else(|| "direct ALSA".to_string())
                    }
                    PcmOwner::Unknown => {
                        owner_name.unwrap_or_else(|| "another process".to_string())
                    }
                    PcmOwner::Idle => unreachable!(),
                };
                return Err(format!(
                    "the device rate is owned by {label}; stop audio before changing it"
                ));
            }
            /* The idle device write (SET_RATE), not the stream-follow
             * SampleRate op: the latter is a no-op for UC and ISO
             * personalities, so the model rate diverged from the
             * device rate on the headless path.  The confirmed rate
             * is stored by the device method. */
            self.device
                .submit_now(WriteOp::SampleRateIdle(value as u32))
                .map_err(|error| error.to_string())?;
            let profile = mixer_profile::for_device(self.device.as_device());
            let present =
                mixer_profile::present_channels(profile, self.device.settings().sample_rate);
            self.note_configuration(&present);
        }
        if let Some(value) = change.get("pitch_percent").and_then(|v| v.as_f64()) {
            self.device.submit_now(WriteOp::Pitch(value as f32))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("line_in_ref").and_then(|v| v.as_u64()) {
            self.device.submit_now(WriteOp::LineInRef(value as u16))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("line_in_ref_58").and_then(|v| v.as_u64()) {
            if mixer_profile::for_device(self.device.as_device()).model == "Fireface UC" {
                self.device.submit_now(WriteOp::LineInRef(value as u16))
                    .map_err(|error| error.to_string())?;
            } else {
                self.device.submit_now(WriteOp::LineInRef58(value as u16))
                    .map_err(|error| error.to_string())?;
            }
        }
        if let Some(value) = change.get("line_out_ref").and_then(|v| v.as_u64()) {
            self.device.submit_now(WriteOp::LineOutRef(value as u16))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("phones_ref").and_then(|v| v.as_u64()) {
            self.device.submit_now(WriteOp::PhonesRef(value as u16))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("width").and_then(|v| v.as_f64()) {
            self.device.submit_now(WriteOp::Width(value as f32))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("an12").and_then(|v| v.as_bool()) {
            self.device.submit_now(WriteOp::An12(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("input_link").and_then(|v| v.as_bool()) {
            self.device.submit_now(WriteOp::InputLink(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change.get("eq_for_record").and_then(|v| v.as_bool()) {
            self.device.submit_now(WriteOp::EqForRecord(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change
            .get("optical_out_spdif")
            .and_then(|v| v.as_bool())
        {
            self.device.submit_now(WriteOp::OpticalSpdif(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change
            .get("word_clock_termination")
            .and_then(|v| v.as_bool())
        {
            self.device.submit_now(WriteOp::WordClockTermination(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change
            .get("word_clock_single_speed")
            .and_then(|v| v.as_bool())
        {
            self.device.submit_now(WriteOp::WordClockSingleSpeed(value))
                .map_err(|error| error.to_string())?;
        }
        if let Some(value) = change
            .get("spdif_professional")
            .and_then(|v| v.as_bool())
        {
            self.device.submit_now(WriteOp::SpdifProfessional(value))
                .map_err(|error| error.to_string())?;
        }
        Ok(audio_snapshot(self.device.as_device()))
    }

    fn blob(&self) -> Vec<u8> {
        let mut records = decode_records(&serialize::serialize(self.device.as_device()));
        // The cell store is authoritative.  The serializer seeds it from the
        // device projection, but every served cell leaf comes from here so a
        // reset or a load keeps the stored value.
        records.retain(|(key, _)| crate::state_map::cell_source_block(key).is_none());
        for (&(block, source, dest), cell) in &self.cells {
            if !cell.materialised {
                continue;
            }
            let dest = dest as usize;
            let source = source as usize;
            if !self.cell_displayed(block, source, dest) {
                continue;
            }
            records.push((
                crate::state_map::cell_key(source as u8, dest as u8, 0, block),
                f32_value(cell.level),
            ));
            records.push((
                crate::state_map::cell_key(source as u8, dest as u8, 1, block),
                f32_value(cell.pan),
            ));
            // Group membership bits ride every served cell mask, on
            // this legacy path too: cells the model overlay skips
            // (not InSync) must not lose their membership bits.
            let group_mask = self
                .model_channel_id(block, source)
                .map(|id| self.model_group_mask(id))
                .unwrap_or(0);
            records.push((
                crate::state_map::cell_key(source as u8, dest as u8, 2, block),
                f32_value((cell.flags.round() as i64 | group_mask as i64) as f32),
            ));
        }
        self.overlay_cells(&mut records);
        self.overlay_links(&mut records);
        // Host-only strip leaves.  They have no device control, but the host
        // serves them; a loaded or reset value must be part of the state.
        for (key, value) in &self.host_fields {
            let element = key[2] as u16 | (key[3] as u16) << 8;
            let block = ((element >> 12) & 0x7) as u8;
            if block > 2 {
                continue;
            }
            let display = ((element >> 4) & 0xff) as usize;
            let internal = if block == 2 {
                display_to_internal(self.device.as_device(), display)
            } else {
                display
            };
            let linked = match block {
                0 => self.device.input_pair_linked(internal / 2),
                1 => self.device.playback_linked(internal / 2),
                2 => self.device.output_linked(internal / 2),
                _ => false,
            };
            if display % 2 == 1 && linked {
                continue;
            }
            if let Some(record) = records.iter_mut().find(|(existing, _)| existing == key) {
                record.1 = f32_value(*value);
            } else {
                records.push((*key, f32_value(*value)));
            }
        }
        self.overlay_layout_fields(&mut records);
        // The Main bus is destination 0 and is part of the cell store above.
        records.push((
            [0x23, 0, 0, 0x30],
            f32_value(if self.pfl_mode { 1.0 } else { 0.0 }),
        ));
        records.push((
            [0x41, 0, 0, 0xb0],
            f32_value(if self.pfl_exclusive { 1.0 } else { 0.0 }),
        ));
        // Block-5 subcommand 5 is the host flag: the Remote client shows
        // "(disconnected)" from it.  A served state always holds a unit.
        records.push((serialize::block5_key(0x0005), f32_value(1.0)));
        records.push((SEQUENCE_KEY, f32_value(self.sequence as f32)));
        // The state-session id belongs to the HTTP fetch, not the model.  The
        // HTTP handler replaces this placeholder with the fetch's id.
        records.push((SESSION_ID_KEY, f32_value(0.0)));
        // The authoritative in-memory model serves the input booleans it has
        // confirmed.  The rest of the state is still projected from the
        // device until the action path owns those fields too.
        self.overlay_input_bools(&mut records);
        self.overlay_playback_bools(&mut records);
        self.overlay_output_bools(&mut records);
        self.overlay_input_numbers(&mut records);
        self.overlay_labels(&mut records);
        let mut present: std::collections::HashSet<[u8; 4]> =
            records.iter().map(|(key, _)| *key).collect();
        // The sample rate is live device state, not a saved record.  A seed
        // can carry a stale rate from another session, so serve the current
        // model rate instead.
        let rate_key = serialize::block5_key(0x0004);
        // The seed and the client's own records win over the factory
        // defaults; the defaults fill only what neither supplies.  A channel
        // record on the hidden side of a linked pair is not part of the served
        // state: the host keeps only the three mono fields there (S1).
        for (key, value) in &self.extra {
            if *key == rate_key
                || self.extra_is_hidden_channel_field(key)
                || self.extra_is_hidden_output_fader(key)
            {
                continue;
            }
            if present.insert(*key) {
                records.push((*key, *value));
            }
        }
        if present.insert(rate_key) {
            records.push((
                rate_key,
                f32_value(sample_rate_index(self.device.settings().sample_rate)),
            ));
        }
        for (key, value) in serialize::default_channel_status(self.device.as_device()) {
            if present.insert(key) {
                records.push((key, value));
            }
        }
        for (key, value) in serialize::default_block3(self.device.as_device()) {
            if present.insert(key) {
                records.push((key, value));
            }
        }
        for (key, value) in self.block5_records() {
            if present.insert(key) {
                records.push((key, value));
            }
        }
        self.overlay_group_flags(&mut records);
        self.overlay_fader_masks(&mut records);
        // Block-3 0x0000 is the one-based snapshot slot of the last recall.
        if self.snapshot_current > 0 {
            let key = serialize::block3_key(0x0000);
            let value = crate::record::f32_value(self.snapshot_current as f32);
            if let Some(record) = records.iter_mut().find(|(existing, _)| *existing == key) {
                record.1 = value;
            } else {
                records.push((key, value));
            }
        }
        // The registration key is a session command, not a device parameter.
        // TMFX omits it from `?t=all`; a saved state must never carry it.
        records.retain(|(key, _)| !crate::udp::is_session_record(key));
        // A hidden channel serves only its mono device fields.  Enforce the
        // rule on the whole blob, including names and status records that do
        // not come from the seed extras.
        records.retain(|(key, _)| {
            !self.extra_is_hidden_channel_field(key)
                && !self.extra_is_hidden_output_fader(key)
        });
        // A model without the vendor DSP serves no EQ or dynamics strip
        // records, whatever fields a reset or a loaded document left in
        // the state store or the extras. The serializer gates its own
        // records; this retain covers the overlay and extra records.
        if !self.device.capabilities().protocol_features {
            records.retain(|(key, _)| {
                let element = key[2] as u16 | (key[3] as u16) << 8;
                let block = (element >> 12) & 0x7;
                let property = key[0] as u16 | (key[1] as u16) << 8;
                block > 2
                    || crate::state_map::cell_source_block(key).is_some()
                    || !(0x0015..=0x002f).contains(&property)
            });
        }
        if self.seed_order.is_empty() {
            records.sort_by(|a, b| a.0.cmp(&b.0));
        } else {
            // Preserve the seed order.  The client builds its channel list
            // from the record order; a key-sorted blob leaves it with a
            // broken layout.  Records added by the live model follow the
            // seed records in their generation order.
            let rank: std::collections::HashMap<Key, usize> = self
                .seed_order
                .iter()
                .enumerate()
                .map(|(index, key)| (*key, index))
                .collect();
            records.sort_by_key(|(key, _)| rank.get(key).copied().unwrap_or(usize::MAX));
        }
        encode_records(&records)
    }

    fn persist(&self) -> Vec<u8> {
        let mut records = decode_records(&self.blob());
        for (&(family, slot), values) in &self.presets {
            let Some(entry) = Self::preset_family(family) else {
                continue;
            };
            for (index, &property) in entry.properties.iter().enumerate() {
                if let Some(value) = values.get(&property) {
                    records.push((
                        preset_record_key(family, slot, index as u8),
                        f32_value(*value),
                    ));
                }
            }
        }
        encode_records(&records)
    }

    fn persist_live_state(&self) -> Vec<u8> {
        crate::live_state::encode_snapshot(self.live_state_snapshot())
    }

    fn live_state_generation(&self) -> Option<u64> {
        Some(self.generation)
    }

    fn live_state_snapshot(&self) -> crate::live_state::Snapshot {
        let profile = mixer_profile::for_device(self.device.as_device());
        let mut mixer = mixer_projection::project(self.device.as_device(), profile);
        self.apply_labels_to_state(&mut mixer);
        // Layout state is host presentation state, not a device value.  The
        // projection cannot rebuild it, so carry the typed hide state and
        // layout mask into the persisted document.
        for (id, channel) in &self.state.channels {
            for field in [FieldId::HideState, FieldId::Reserved1] {
                if let Some(value) = channel.fields.get(&field) {
                    mixer
                        .channels
                        .entry(*id)
                        .or_default()
                        .fields
                        .insert(field, value.clone());
                }
            }
        }
        for ((source, destination), cell) in &self.state.cells {
            let Source::Channel(channel) = source else {
                continue;
            };
            if channel.family == Family::Input && cell.level.meta.sync == Sync::InSync {
                mixer
                    .cells
                    .insert((*source, *destination), cell.clone());
            }
        }
        // Save the link state from the device.  A link changed in the unit
        // must reach the next restore even when the model has not polled it.
        let link_meta = ValueMeta::new(
            Authority::Device,
            Sync::InSync,
            Storage::Primary,
            Persistence::Snapshot,
        );
        for (family, count) in [
            (Family::Input, self.device.inputs().len()),
            (Family::Playback, self.device.playbacks().len()),
            (Family::Output, self.device.outputs().len()),
        ] {
            for index in 0..count {
                let id = match family {
                    Family::Output => {
                        mixer_projection::output_id(self.device.as_device(), profile, index)
                    }
                    _ => mixer_projection::family_id(profile, family, index),
                };
                let Some(id) = id else {
                    continue;
                };
                let joined = match family {
                    Family::Input => self.device.input_pair_linked(index / 2),
                    Family::Playback => self.device.playback_linked(index / 2),
                    Family::Output => self.device.output_linked(index / 2),
                };
                mixer
                    .channels
                    .entry(id)
                    .or_default()
                    .fields
                    .insert(
                        FieldId::Link,
                        FieldValue {
                            value: Value::Bool(joined),
                            meta: link_meta,
                        },
                    );
            }
        }
        let order: Vec<Key> = if self.seed_order.is_empty() {
            decode_records(&self.blob())
                .into_iter()
                .map(|(key, _)| key)
                .collect()
        } else {
            self.seed_order.clone()
        };
        crate::live_state::snapshot(
            self.device.as_device(),
            profile,
            mixer,
            self.host_document(),
            order,
        )
    }

    fn load_live_state(&mut self, data: &[u8]) -> Result<Vec<Record>, String> {
        self.load_live_state_seeded(data, None)
    }

    /// Load a typed document, filling fields introduced after the document
    /// version from the unit snapshot.
    fn load_live_state_seeded(
        &mut self,
        data: &[u8],
        seed: Option<&MixerState>,
    ) -> Result<Vec<Record>, String> {
        if !self.journal_suppressed {
            let snapshot = self.persist_live_state();
            self.journal_pending = Some(snapshot);
        }
        let parsed = crate::live_state::parse(data)?;
        let defaults_version = parsed.defaults_version;
        let profile = mixer_profile::for_device(self.device.as_device());
        if let Some(model) = &parsed.profile_model {
            if model != profile.model {
                return Err(format!(
                    "live state belongs to {model}; this device is {}",
                    profile.model
                ));
            }
        }
        if !parsed.typed() {
            log::info!("state: loading the legacy record blob");
            let mut records = parsed.legacy_records;
            if !parsed.record_order.is_empty() {
                let rank: std::collections::HashMap<Key, usize> = parsed
                    .record_order
                    .iter()
                    .enumerate()
                    .map(|(index, key)| (*key, index))
                    .collect();
                records.sort_by_key(|(key, _)| rank.get(key).copied().unwrap_or(usize::MAX));
            }
            let was_suppressed = self.journal_suppressed;
            self.journal_suppressed = true;
            let changed = self.load_state(&records);
            self.journal_suppressed = was_suppressed;
            if !changed.is_empty() {
                if let Some(entry) = self.journal_pending.take() {
                    self.journal_finish_entry(Some(entry));
                }
            } else {
                self.journal_pending = None;
            }
            self.reconcile_links();
            self.repair_linked_output_cells();
            return Ok(changed);
        }

        let mut mixer = parsed
            .mixer
            .ok_or_else(|| "typed document has no mixer".to_string())?;
        let host = parsed
            .host
            .ok_or_else(|| "typed document has no host stores".to_string())?;
        if defaults_version < crate::mixer_projection::DEFAULTS_VERSION {
            if let Some(seed) = seed {
                merge_seed_fields(&mut mixer, seed);
            }
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        // Reject a document that cannot describe this device before any
        // materialisation or device write.
        validate_mixer(&mixer, profile)?;
        // The document stores only the values that differ from the default
        // baseline.  Restore the full model before serializing it to the
        // device and the served state.
        mixer_projection::materialize(self.device.as_device(), profile, &mut mixer);
        let reference_groups = ReferenceGroupValues::from_mixer(&mixer);
        self.apply_mixer_settings(&mixer)?;

        // Stores that load_state does not own.  Block 5 is set before the
        // load so the block-5 chunk pass keeps the typed slots.
        self.ext_in = (
            host.runtime.ext_in_on,
            host.runtime.ext_in_source.map(|source| source as usize),
            host.runtime.ext_in_gain,
        );
        self.pfl_mode = host.runtime.pfl_mode;
        self.pfl_exclusive = host.runtime.pfl_exclusive;
        self.surround_51 = host.runtime.surround_51;
        self.surround_71 = host.runtime.surround_71;
        self.groups = crate::groups::Groups::from_documents(&host.groups);
        let global_members = host
            .global_fader_members
            .iter()
            .filter_map(|member| {
                let family = match member.family {
                    0 => Family::Input,
                    1 => Family::Playback,
                    2 => Family::Output,
                    _ => return None,
                };
                Some(crate::mixer_model::ChannelId::new(
                    family, member.port, member.lane,
                ))
            })
            .collect();
        self.groups.set_global_members(global_members);
        self.groups
            .set_global_enabled(host.global_fader_enabled || host.free_fader);
        self.layouts = Default::default();
        for layout in &host.layouts {
            let slot = layout.slot as usize;
            if slot >= self.layouts.len() {
                continue;
            }
            let members = layout
                .members
                .iter()
                .filter_map(|member| {
                    let family = match member.family {
                        0 => Family::Input,
                        1 => Family::Playback,
                        2 => Family::Output,
                        _ => return None,
                    };
                    Some((
                        crate::mixer_model::ChannelId::new(
                            family,
                            member.port,
                            member.lane,
                        ),
                        member.hide,
                    ))
                })
                .collect();
            self.layouts[slot] = Some(members);
        }
        let scene_retained = host
            .retained
            .clone()
            .map(crate::live_state::decode_mixer)
            .transpose()?
            .unwrap_or_default();
        if self.scene_apply {
            // A scene apply keeps the channels already retained for the
            // current configuration and adds any retained state the scene
            // carries.
            for (id, channel) in scene_retained.channels {
                self.retained.channels.entry(id).or_insert(channel);
            }
            for (key, cell) in scene_retained.cells {
                self.retained.cells.entry(key).or_insert(cell);
            }
        } else {
            self.retained = scene_retained;
        }
        self.block5 = host
            .block5
            .iter()
            .map(|entry| ((entry.base, entry.slot), entry.bytes))
            .collect();
        self.block5_pending = [0u8; 32];
        self.snapshots = host
            .snapshots
            .iter()
            .map(|bytes| {
                if bytes.is_empty() {
                    None
                } else {
                    Some(bytes.clone())
                }
            })
            .collect();
        self.snapshots.resize(8, None);
        self.snapshot_current = host.snapshot_current;

        // Apply the saved link state first.  The link law's precondition is
        // the device's current link, which the model cache may not hold after
        // a reconnect or a configuration change.  Rebuild the cache from the
        // device before the transition; a stale cache would skip a real join
        // and leave the pair split.  The monitor assignments must be settled
        // before this link pass, so a saved split is judged against the
        // chosen Main/Phones assignment and not against the settings the
        // device happened to open with (which fall back to the factory
        // Main Out pair).  Only the model settings move here; the records
        // pass below writes the assignments to the device.
        self.apply_monitor_assignments_to_settings(&mixer);
        self.refresh_link_leaves();
        let link_records = self.mixer_link_records(&mixer, profile);
        if !link_records.is_empty() {
            let _ = self.load_state(&link_records);
        }

        // The typed mixer is the source for every mixer field.  The host
        // stores follow it so the authoritative cell and host values win.
        let mut records =
            decode_records(&crate::serialize::serialize_state(self.device.as_device(), profile, &mixer));
        for cell in &host.cells {
            if !cell.materialised
                || !self.cell_displayed(
                    cell.block,
                    cell.source as usize,
                    cell.destination as usize,
                )
            {
                // A hidden odd cell is not served, but it is still the
                // stored send for its side of a split destination.  Keep it
                // in the working store so the full-mixer replay writes both
                // sides instead of leaving the old device value in place.
                if cell.block == serialize::BLOCK_SOURCE_INPUT
                    || cell.block == serialize::BLOCK_SOURCE_PLAYBACK
                {
                    self.cells.insert(
                        (
                            cell.block,
                            cell.source as u8,
                            cell.destination as u8,
                        ),
                        CellValue {
                            level: cell.level,
                            pan: cell.pan,
                            flags: cell.flags,
                            materialised: cell.materialised,
                        },
                    );
                }
                continue;
            }
            records.push((
                crate::state_map::cell_key(cell.source, cell.destination, 0, cell.block),
                f32_value(cell.level),
            ));
            records.push((
                crate::state_map::cell_key(cell.source, cell.destination, 1, cell.block),
                f32_value(cell.pan),
            ));
            records.push((
                crate::state_map::cell_key(cell.source, cell.destination, 2, cell.block),
                f32_value(cell.flags),
            ));
        }
        for field in &host.host_fields {
            let key = crate::state_map::channel_key(
                field.block,
                field.channel,
                field.property,
                0,
            );
            if self.extra_is_hidden_channel_field(&key)
                || self.extra_is_hidden_output_fader(&key)
            {
                continue;
            }
            records.push((key, f32_value(field.value)));
        }
        // Opaque records are the migration fallback for fields the typed
        // stores do not own.  A record whose field is now typed must not
        // override the typed value: a stale link, cell or monitor record in
        // an old document would otherwise split a linked pair or restore an
        // old send after the typed store has settled it.
        for record in &host.opaque {
            let key = record.key;
            if is_link_record(&key)
                || is_monitor_assignment_record(&key)
                || crate::state_map::cell_source_block(&key).is_some()
                || serialize::effect_property(&key).is_some()
                || serialize::block5_chunk(self.device.as_device(), &key).is_some()
            {
                continue;
            }
            records.push((key, record.value));
        }
        records.push((SEQUENCE_KEY, f32_value(host.sequence as f32)));

        let changed = self.load_state_with(&records, true);
        // The typed mixer carries the user labels and the host trim values
        // that have no wire record.  Restore both after the record pass so
        // the empty name records cannot clear a saved label.
        self.load_labels_from_mixer(&mixer);
        self.apply_mixer_trims(&mixer);
        // Restore the exact structured stores, including hidden leaves and
        // the materialised flag that the record path recomputes.  A saved
        // level above the fader maximum is clamped with the device write, so
        // the restored leaf keeps the value the device can hold.
        let level_max: Vec<f32> = host
            .cells
            .iter()
            .map(|cell| {
                self.cell_level_max(
                    cell.block,
                    cell.source as usize,
                    cell.destination as usize,
                )
            })
            .collect();
        self.cells = host
            .cells
            .iter()
            .zip(level_max)
            .filter(|(cell, _)| cell.destination != 0)
            .map(|(cell, max)| {
                (
                    (cell.block, cell.source, cell.destination),
                    CellValue {
                        level: cell.level.min(max),
                        pan: cell.pan,
                        flags: cell.flags,
                        materialised: cell.materialised,
                    },
                )
            })
            .collect();
        // A linked source pair has one authoritative fader on its even
        // channel.  A saved hidden odd cell can be stale; the mirror law
        // restores it so the served matrix and the input-record comparison
        // use the same value.
        self.mirror_linked_source_cells();
        self.recompute_main_display();
        self.sync_main_cells();
        self.host_fields = host
            .host_fields
            .iter()
            .map(|field| {
                (
                    crate::state_map::channel_key(field.block, field.channel, field.property, 0),
                    field.value,
                )
            })
            .collect();
        self.link_leaves = host
            .link_leaves
            .iter()
            .map(|leaf| ((leaf.block, leaf.channel), leaf.joined))
            .collect();
        self.block5 = host
            .block5
            .iter()
            .map(|entry| ((entry.base, entry.slot), entry.bytes))
            .collect();
        self.block5_pending = [0u8; 32];
        self.snapshots = host
            .snapshots
            .iter()
            .map(|bytes| {
                if bytes.is_empty() {
                    None
                } else {
                    Some(bytes.clone())
                }
            })
            .collect();
        self.snapshots.resize(8, None);
        self.snapshot_current = host.snapshot_current;
        self.presets.clear();
        for entry in &host.presets {
            self.presets
                .entry((entry.family, entry.slot))
                .or_default()
                .insert(entry.property, entry.value);
        }
        self.sequence = host.sequence;
        if !parsed.record_order.is_empty() {
            self.seed_order = parsed.record_order;
        }
        self.refresh_state();
        self.normalize_reference_groups(reference_groups);
        // Layout state is host presentation state.  The device projection
        // cannot rebuild it, so restore it after the refresh.
        for (id, channel) in &mixer.channels {
            for field in [FieldId::HideState, FieldId::Reserved1] {
                if let Some(value) = channel.fields.get(&field) {
                    self.state
                        .channels
                        .entry(*id)
                        .or_default()
                        .fields
                        .insert(field, value.clone());
                }
            }
        }
        // The typed document does not carry the Main cache as an owner.
        // Derive it from the restored primary cells, then let the model follow.
        self.recompute_main_display();
        self.sync_main_cells();
        // The saved link leaves can outlive a refusal or a device-side change.
        // The device read-back is the postcondition for every link.  Run the
        // link law only for a pair whose saved leaf and the device disagree:
        // that is the transition the load performed, and the saved cells are
        // its input.
        self.reconcile_links();
        let mut repaired = false;
        for leaf in &host.link_leaves {
            if leaf.channel % 2 != 0 {
                continue;
            }
            let actual = self.source_linked(leaf.block, leaf.channel as usize);
            if actual == leaf.joined {
                continue;
            }
            match leaf.block {
                serialize::BLOCK_SOURCE_OUTPUT => {
                    self.normalise_output_pair(leaf.channel as usize, actual)
                }
                serialize::BLOCK_SOURCE_INPUT | serialize::BLOCK_SOURCE_PLAYBACK => {
                    self.normalise_source_pair(leaf.block, leaf.channel as usize, actual)
                }
                _ => continue,
            }
            repaired = true;
        }
        if repaired {
            self.mirror_linked_source_cells();
            self.recompute_main_display();
            self.sync_main_cells();
        }
        self.repair_linked_output_cells();
        self.last_state = Some(decode_records(&self.blob()).into_iter().collect());
        if !changed.is_empty() {
            if let Some(entry) = self.journal_pending.take() {
                self.journal_finish_entry(Some(entry));
            }
        } else {
            self.journal_pending = None;
        }
        Ok(changed)
    }

    /// Apply a scene through the same typed semantic path as a client write.
    ///
    /// Validation runs before any device write.  A rejected change stops the
    /// apply and reports the applied prefix and the failed address; the device
    /// is not rolled back.
    fn apply_scene(&mut self, data: &[u8]) -> Result<SceneApplyReport, String> {
        self.last_load_failure = None;
        let previous = self.scene_apply;
        self.scene_apply = true;
        let result = self.load_live_state(data);
        self.scene_apply = previous;
        let changed = result?;
        let failed = self.last_load_failure.take();
        let applied = failed
            .and_then(|key| changed.iter().position(|(changed_key, _)| *changed_key == key))
            .unwrap_or(changed.len());
        Ok(SceneApplyReport {
            status: if failed.is_some() {
                ApplyStatus::Partial
            } else {
                ApplyStatus::Complete
            },
            applied,
            failed,
            changed,
        })
    }

    fn set_monitor_level(
        &mut self,
        path: crate::mixer_model::PathId,
        db: f32,
    ) -> WriteOutcome {
        CoreBackend::set_monitor_level(self, path, db)
    }

    fn set_monitor_mute(
        &mut self,
        path: crate::mixer_model::PathId,
        on: bool,
    ) -> WriteOutcome {
        CoreBackend::set_monitor_mute(self, path, on)
    }

    fn apply(&mut self, records: &[Record]) -> Vec<Record> {
        // The served state is the record set the client sees.  A write can
        // add or remove records as well as change values (a split adds the
        // odd channel's strip and cells), so the delta is the difference
        // between the state before and after the write.  A record that leaves
        // the state cannot be expressed in a key/value delta; the client
        // rebuilds it from the link record, as TotalMix Remote does.
        let journal_entry = if self.journal_suppressed {
            None
        } else if let Some(pending) = self.journal_pending.take() {
            Some(pending)
        } else {
            Some(self.persist_live_state())
        };
        let before: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let log_sets = std::env::var_os("TOTALCONTROL_LOG_SETS").is_some();
        for (key, value) in records {
            if log_sets {
                log::info!(
                    "set {:02x?} = {}",
                    key,
                    crate::record::value_f32(value)
                );
            }
            // The host accepts only a key with odd parity; an even-parity
            // key is ignored before it reaches the model.
            if !key_has_odd_parity(key) {
                continue;
            }
            // The layout mask 0x0033 is computed by the builder from
            // leaf-0x30 sub-values; a client set stores no leaf (the
            // host rejects it on input/playback and serves the computed
            // mask on every family).  Ignore channel 0x0033 sets.
            {
                let element = u16::from_le_bytes([key[2], key[3]]);
                let property = u16::from_le_bytes([key[0], key[1]]);
                if ((element >> 12) & 0x7) <= 2 && property == 0x0033 {
                    continue;
                }
            }
            // A channel scalar record is identified by the kind nibble in
            // the element low byte.  The input booleans are the first fields
            // owned by the authoritative model.  They run as semantic
            // actions: model transition, write plan, device write and
            // read-back reconciliation.
            if !self.semantic_record(key, value)
                && !self.write(*key, *value)
            {
                // The model has no field for this record.  Keep it opaquely,
                // so a client change to block 3/5 survives a restart and is
                // served back in the state blob.
                self.remember_extra(*key, *value);
            }
        }
        // The device is the ground truth for every link.  Reconcile after the
        // action so a cache that went stale (a load, a refused write, a
        // device-side change) cannot keep serving a link the device does not
        // have.
        self.reconcile_links();
        let mut current: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        current.remove(&SEQUENCE_KEY);
        current.remove(&SESSION_ID_KEY);
        let mut changed: Vec<Record> = current
            .iter()
            .filter(|(key, value)| before.get(*key) != Some(*value))
            .filter(|(key, _)| !is_static_status_record(key))
            .map(|(key, value)| (*key, *value))
            .collect();

        if !self.suppress_delta.is_empty() {
            let silent: Vec<Record> = changed
                .iter()
                .filter(|(key, _)| self.suppress_delta.contains(key))
                .cloned()
                .collect();
            changed.retain(|(key, _)| !self.suppress_delta.contains(key));
            if let Some(previous) = self.last_state.as_mut() {
                for (key, value) in silent {
                    previous.insert(key, value);
                }
            }
            self.suppress_delta.clear();
        }
        if !changed.is_empty() {
            self.sequence = self.sequence.wrapping_add(1);
            // Absorb the client's own writes into the poll baseline.  The
            // device-originated delta must not echo them back to the client.
            // Only the changed keys are updated, so a concurrent device
            // change on another key is still reported by the next poll.
            if let Some(previous) = self.last_state.as_mut() {
                for (key, _) in &changed {
                    if let Some(value) = current.get(key) {
                        previous.insert(*key, *value);
                    }
                }
            }
        }
        if self.last_state.is_none() {
            self.last_state = Some(current);
        }
        self.generation = self.generation.wrapping_add(1);
        if !changed.is_empty() {
            self.journal_finish_entry(journal_entry);
        }
        changed
    }

    fn write_full_mixer(&mut self) -> WriteOutcome {
        // The server cell store is the authority.  Replay every primary
        // hardware cell through the same cell rows and write plan the live
        // action uses; the UCX path must not return early and the UC path must
        // not rewrite the device model instead of the server store.
        let mut cells: Vec<(u8, usize, usize, f32, f32, bool)> = Vec::new();
        for (block, source_count) in [
            (
                serialize::BLOCK_SOURCE_INPUT,
                self.device.inputs().len(),
            ),
            (
                serialize::BLOCK_SOURCE_PLAYBACK,
                self.device.playbacks().len(),
            ),
        ] {
            for source in 0..source_count {
                for dest in HARDWARE_DESTINATION_BASE
                    ..HARDWARE_DESTINATION_BASE + self.device.outputs().len()
                {
                    if !self.full_mixer_cell_is_primary(block, source, dest) {
                        continue;
                    }
                    let stored = self
                        .cells
                        .get(&(block, source as u8, dest as u8))
                        .copied();
                    let cell = stored.unwrap_or(CellValue {
                        level: serialize::CELL_OFF_DB,
                        pan: 0.0,
                        flags: 0.0,
                        materialised: false,
                    });
                    cells.push((
                        block,
                        source,
                        dest,
                        cell.level,
                        cell.pan,
                        stored.is_some(),
                    ));
                }
            }
        }
        let previous = self.begin_action();
        self.loading = true;
        for (block, source, dest, level, pan, stored) in cells {
            self.run_cell_laws(block, source, dest, 0, level);
            if stored {
                self.run_cell_laws(block, source, dest, 1, pan);
            }
        }
        self.loading = false;
        let outcome = self.finish_action(previous);
        if !matches!(outcome, WriteOutcome::Acked | WriteOutcome::Confirmed) {
            log::warn!("full mixer write was not acknowledged: {outcome:?}");
        }
        self.recompute_main_display();
        self.sync_main_cells();
        self.apply_main_to_device();
        self.refresh_state();
        self.generation = self.generation.wrapping_add(1);
        outcome
    }

    fn load_state(&mut self, records: &[Record]) -> Vec<Record> {
        self.load_state_with(records, false)
    }

    fn load_failure(&self) -> Option<Key> {
        self.last_load_failure
    }

    fn flush_writes(&mut self) -> Result<(), String> {
        self.device
            .flush_control_writes()
            .map_err(|error| error.to_string())
    }

    fn refresh_derived(&mut self) {
        self.recompute_main_display();
        self.sync_main_cells();
    }

    fn reseed_dump_volumes(&mut self) {
        let volumes = self.device.as_device().dump_output_volumes();
        let gains = self.device.as_device().dump_input_gains();
        if volumes.is_empty() && gains.is_empty() {
            return;
        }
        let applied = volumes.len();
        for (idx, volume) in volumes {
            if let Some(out) = self.device.outputs_mut().get_mut(idx) {
                out.volume = volume;
            }
        }
        if applied > 0 {
            log::info!("reseeded {applied} output fader level(s) from the startup dump");
        }
        for (idx, gain) in gains {
            if let Some(input) = self.device.inputs_mut().get_mut(idx) {
                input.gain = Some(gain);
            }
        }
        self.refresh_state();
    }

    fn poll_changes(&mut self) -> Vec<Record> {
        let _ = self.device.poll_events();
        self.reconcile_input_bools();
        self.reconcile_input_numbers(false);
        self.reconcile_playback_bools();
        self.reconcile_playback_numbers(false);
        self.reconcile_output_bools();
        self.reconcile_output_numbers(false);
        self.reconcile_cells();
        // A monitor output pair is linked by definition. The device
        // bit can still be split by the front panel: the unit does
        // not know the assignment. Re-link it here so served state
        // and device agree before the diff below.
        self.normalize_monitor_links();
        self.reconcile_links();
        // The Main row is derived from the hardware cells.  Seeding
        // runs before the device dump lands, so a playback Main
        // cell can start at its 0 dB fallback; re-derive it here
        // on every poll so the served row converges as soon as
        // the hardware cells do, instead of holding the seed
        // values until some unrelated write recomputes it.
        self.recompute_main_display();
        self.sync_main_cells();
        let current: std::collections::BTreeMap<[u8; 4], [u8; 4]> =
            decode_records(&self.blob()).into_iter().collect();
        let changed = match &self.last_state {
            Some(previous) => current
                .iter()
                .filter(|(key, value)| {
                    **key != SEQUENCE_KEY
                        && **key != SESSION_ID_KEY
                        && previous.get(*key) != Some(*value)
                })
                .filter(|(key, _)| !is_static_status_record(key))
                .map(|(key, value)| (*key, *value))
                .collect(),
            None => Vec::new(),
        };
        if !changed.is_empty() {
            self.generation = self.generation.wrapping_add(1);
        }
        self.last_state = Some(current);
        changed
    }

    fn meters(&mut self) -> [u32; meter::SLOTS] {
        let _ = self.device.poll_events();
        let mut words = [0u32; meter::SLOTS];

        let inputs = self
            .device
            .input_meter_readings()
            .or_else(|| self.device.meters().map(single_reading))
            .unwrap_or_default();
        for (slot, (rms, peak, over)) in inputs.iter().take(meter::BANK_SLOTS).enumerate() {
            words[slot] = meter::word(linear_to_db(*rms), linear_to_db(*peak), *over);
        }

        let playback = self
            .device
            .playback_meter_readings()
            .or_else(|| self.device.playback_meters().map(single_reading))
            .unwrap_or_default();
        for (slot, (rms, peak, over)) in playback.iter().take(meter::BANK_SLOTS).enumerate() {
            words[meter::BANK_SLOTS + slot] =
                meter::word(linear_to_db(*rms), linear_to_db(*peak), *over);
        }

        let outputs = self
            .device
            .output_meter_readings(true)
            .or_else(|| self.device.output_meters(true).map(single_reading))
            .unwrap_or_default();
        fill_output_meters(&mut words, &outputs);

        words
    }
}

/// Fill the output bank from the device readings.
///
/// The device reports output meters in its TotalMix row order (UCX: AN 1/2
/// first, Phones fourth), which is exactly the order the meter frame carries.
/// The reading index is the slot index and no pair remap applies here.
fn fill_output_meters(words: &mut [u32; meter::SLOTS], outputs: &[MeterReading]) {
    for (slot, (rms, peak, over)) in outputs.iter().take(meter::BANK_SLOTS).enumerate() {
        words[2 * meter::BANK_SLOTS + slot] =
            meter::word(linear_to_db(*rms), linear_to_db(*peak), *over);
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    /// Whether one source and one hardware destination is a primary device
    /// write in the complete matrix.  A linked destination has one pair
    /// fader; a linked source has one representative per side on a split
    /// destination.
    fn full_mixer_cell_is_primary(&self, block: u8, source: usize, dest: usize) -> bool {
        if dest < HARDWARE_DESTINATION_BASE {
            return false;
        }
        let offset = dest - HARDWARE_DESTINATION_BASE;
        if offset >= self.device.outputs().len() {
            return false;
        }
        let source_count = match block {
            serialize::BLOCK_SOURCE_INPUT => self.device.inputs().len(),
            serialize::BLOCK_SOURCE_PLAYBACK => self.device.playbacks().len(),
            _ => return false,
        };
        if source >= source_count {
            return false;
        }
        let internal = display_to_internal(self.device.as_device(), offset & !1);
        let split_destination = !self.device.output_linked(internal / 2);
        let side = offset % 2;
        if !split_destination && side == 1 {
            return false;
        }
        let linked_source = if block == serialize::BLOCK_SOURCE_INPUT {
            self.device.input_pair_linked(source / 2)
        } else {
            self.device.playback_linked(source / 2)
        };
        if linked_source {
            if split_destination && source % 2 != side {
                return false;
            }
            if !split_destination && source % 2 == 1 {
                return false;
            }
        }
        true
    }

    /// Apply one record through the semantic channel actions.
    ///
    /// Returns `true` when the record was handled by a typed action.
    fn semantic_record(
        &mut self,
        key: &crate::record::Key,
        value: &crate::record::Value,
    ) -> bool {
        self.last_action_outcome = WriteOutcome::Acked;
        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let block = ((element >> 12) & 0x7) as u8;
        let kind = element & 0x000f;
        if block == 0 && kind == 0 {
            let index = ((element >> 4) & 0xff) as usize;
            let bool_field = match property {
                0x0002 => Some(FieldId::Mute),
                0x0007 => Some(FieldId::Phase),
                0x0008 => Some(FieldId::MsCoding),
                0x000a => Some(FieldId::Pfl),
                0x000d => Some(FieldId::Phantom),
                0x000e => Some(FieldId::Instrument),
                0x000f => Some(FieldId::Record),
                0x0010 => Some(FieldId::AutoSet),
                0x0014 => Some(FieldId::Pad),
                0x0015 => Some(FieldId::LowCutEnabled),
                0x0016 => Some(FieldId::EqEnabled),
                0x0024 => Some(FieldId::AutoLevelEnabled),
                0x0025 => Some(FieldId::DynamicsEnabled),
                _ => None,
            };
            if let Some(field_id) = bool_field {
                let on = value_f32(value) >= 0.5;
                let outcome = self.set_input_bool(index, field_id, on);
                self.last_action_outcome = outcome;
                if outcome != WriteOutcome::Acked {
                    log::warn!(
                        "input {field_id:?} {index} write not acknowledged: {outcome:?}"
                    );
                }
                return true;
            }
            if property == 0x0009 {
                let outcome = self.set_input_number(index, FieldId::Width, value_f32(value));
                if outcome != WriteOutcome::Acked {
                    log::warn!("input width {index} write not acknowledged: {outcome:?}");
                }
                return true;
            }
            if property == 0x0005 {
                let outcome =
                    self.set_input_number(index, FieldId::PreampGain, value_f32(value));
                if outcome != WriteOutcome::Acked {
                    log::warn!("input gain {index} write not acknowledged: {outcome:?}");
                }
                return true;
            }
            if property == 0x0004 {
                let outcome = self.set_input_number(
                    index,
                    FieldId::ReferenceLevel,
                    value_f32(value),
                );
                if outcome != WriteOutcome::Acked {
                    log::warn!(
                        "input reference level {index} write not acknowledged: {outcome:?}"
                    );
                }
                return true;
            }
            if property == 0x000b {
                let outcome =
                    self.set_input_number(index, FieldId::FxSend, value_f32(value));
                if outcome != WriteOutcome::Acked {
                    log::warn!("input FX send {index} write not acknowledged: {outcome:?}");
                }
                return true;
            }
            let state_field = dsp_field(property);
            if let Some(field_id) = state_field {
                let outcome =
                    self.set_input_number(index, field_id, value_f32(value));
                if outcome != WriteOutcome::Acked {
                    log::warn!(
                        "input {field_id:?} {index} write not acknowledged: {outcome:?}"
                    );
                }
                return true;
            }
        }
        // Output phase is the first model-owned output scalar.  The
        // record channel is the display index; the device channel is its
        // internal pair position.
        if block == 2 && kind == 0 && property == 0x0007 {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome =
                self.set_output_bool(index, FieldId::Phase, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output phase {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x0002 {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome =
                self.set_output_bool(index, FieldId::Mute, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output mute {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x000f {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome =
                self.set_output_bool(index, FieldId::Record, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output record {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x000a {
            // An output PFL record stores the leaf only.  It does not
            // activate the cue channel (block-3 property 0x18 is a
            // separate write), verified on the UC.
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome = self.set_output_bool(index, FieldId::Pfl, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!("output pfl {display} write not acknowledged: {outcome:?}");
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x0011 {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome = self.set_output_number(
                index,
                FieldId::TalkbackSelect,
                value_f32(value),
            );
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output talkback select {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x0003 {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome =
                self.set_output_number(index, FieldId::FxReturn, value_f32(value));
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output FX return {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 2 && kind == 0 && property == 0x0004 {
            let display = ((element >> 4) & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let profile = mixer_profile::for_device(self.device.as_device());
            let code = value_f32(value).round().clamp(0.0, 4.0) as u16;
            if profile.model == "Fireface UCX" && index < 8 {
                // The output reference is one group for Phones and one for
                // the three line-output pairs.  A record write runs the same
                // group transition as a live write.
                let outcome = self.set_output_number(
                    index,
                    FieldId::ReferenceLevel,
                    code as f32,
                );
                if outcome != WriteOutcome::Acked {
                    log::warn!(
                        "output reference {display} write not acknowledged: {outcome:?}"
                    );
                }
                return true;
            }
            // The UC output property 0x0004 is the Chan Level strip leaf:
            // a raw linear value clamped to 0..=4, stored per channel and
            // independent of the fader column (verified on the UC).  The
            // device register keeps the rounded code.
            let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
                return false;
            };
            let Some(output) = self.device.outputs_mut().get_mut(index) else {
                return false;
            };
            output.ref_level = code as u8;
            output.strip_level = value_f32(value).clamp(0.0, 4.0);
            self.state.channels.entry(id).or_default().fields.insert(
                FieldId::ReferenceLevel,
                FieldValue {
                    value: Value::Number(value_f32(value).clamp(0.0, 4.0)),
                    meta: ValueMeta::new(
                        Authority::Host,
                        Sync::InSync,
                        Storage::Primary,
                        Persistence::Snapshot,
                    ),
                },
            );
            return true;
        }
        if block == 2 && kind == 0 {
            if let Some(field_id) = dsp_field(property) {
                let display = ((element >> 4) & 0xff) as usize;
                let index = display_to_internal(self.device.as_device(), display);
                let outcome =
                    self.set_output_dsp(index, property, field_id, value_f32(value));
                self.last_action_outcome = outcome;
                if outcome != WriteOutcome::Acked {
                    log::warn!(
                        "output {field_id:?} {display} write not acknowledged: {outcome:?}"
                    );
                }
                return true;
            }
        }
        if block == 1 && kind == 0 && property == 0x0007 {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome =
                self.set_playback_bool(index, FieldId::Phase, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback phase {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x0002 {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome =
                self.set_playback_bool(index, FieldId::Mute, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback mute {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x000a {
            let index = ((element >> 4) & 0xff) as usize;
            let on = value_f32(value) >= 0.5;
            let outcome = self.set_playback_bool(index, FieldId::Pfl, on);
            if outcome != WriteOutcome::Acked {
                log::warn!("playback PFL {index} write not acknowledged: {outcome:?}");
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x000f {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome =
                self.set_playback_bool(index, FieldId::Record, value_f32(value) >= 0.5);
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback record {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x0008 {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome = self.set_playback_bool(
                index,
                FieldId::MsCoding,
                value_f32(value) >= 0.5,
            );
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback M/S {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x0009 {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome =
                self.set_playback_number(index, FieldId::Width, value_f32(value));
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback width {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if block == 1 && kind == 0 && property == 0x000b {
            let index = ((element >> 4) & 0xff) as usize;
            let outcome =
                self.set_playback_number(index, FieldId::FxSend, value_f32(value));
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "playback FX send {index} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if key[3] & 0x7f == 0x42 && property & 0xff == 0 {
            let display = (element & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome = self.set_output_number(
                index,
                FieldId::OutputFaderLevel,
                value_f32(value),
            );
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output fader {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        if key[3] & 0x7f == 0x42 && property & 0xff == 1 {
            let display = (element & 0xff) as usize;
            let index = display_to_internal(self.device.as_device(), display);
            let outcome = self.set_output_number(
                index,
                FieldId::OutputFaderBalance,
                value_f32(value),
            );
            if outcome != WriteOutcome::Acked {
                log::warn!(
                    "output fader balance {display} write not acknowledged: {outcome:?}"
                );
            }
            return true;
        }
        false
    }

    /// Load one state record set.
    ///
    /// `derive_main` selects the typed-document rule: the saved Main cache is
    /// not replayed, and the Main row is derived from the primary cells after
    /// the write pass.  The legacy blob keeps the measured replay, where the
    /// saved Main leaves are the final display.
    fn load_state_with(&mut self, records: &[Record], derive_main: bool) -> Vec<Record> {
        let kind = if self.scene_apply {
            TransitionKind::Scene
        } else {
            TransitionKind::TypedLoad
        };
        let before = self.state.clone();
        let Some(order) = compiled_law_order(kind, Direction::Any, LawContext::ANY) else {
            self.last_load_failure = Some([0x00; 4]);
            return Vec::new();
        };
        if !order.contains(&LawId::LoadOrder) {
            log::warn!("{kind:?} row has no LoadOrder law");
            self.last_load_failure = Some([0x00; 4]);
            return Vec::new();
        }
        let mut changed = Vec::new();
        for law in order {
            match law {
                // The ordered pass establishes the mute gate, the links,
                // the cell pans/levels and the derived Main row.
                LawId::LoadOrder => changed = self.load_state_ordered(records, derive_main),
                // The mute gate is part of the ordered pass; a refusal and
                // the postcondition are reported through `last_load_failure`
                // and `last_action_outcome`.
                LawId::LoadMuteGate | LawId::LoadRefusal | LawId::LoadPostcondition => {}
                other => log::warn!("{kind:?} row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(kind, &before);
        changed
    }

    fn load_state_ordered(&mut self, records: &[Record], derive_main: bool) -> Vec<Record> {
        // The Remote client builds its channel list from the record order.
        // Keep the loaded order for the served blob; new records append.
        self.seed_order = records.iter().map(|(key, _)| *key).collect();
        // Host-only state travels in private records next to the served
        // records.  It is persisted with the live state but never served to
        // a client, so it is split off before the client load.
        let mut client_records = Vec::with_capacity(records.len());
        self.presets.clear();
        for (key, value) in records {
            if let Some((family, slot, index)) = parse_preset_record_key(key) {
                if let Some(entry) = Self::preset_family(family) {
                    if let Some(&property) = entry.properties.get(index as usize) {
                        self.presets
                            .entry((family, slot))
                            .or_default()
                            .insert(property, value_f32(value));
                    }
                }
                continue;
            }
            client_records.push((*key, *value));
        }
        let records: &[Record] = &client_records;
        // A saved state already contains the level each action produced.
        // Replaying Recall would move the monitor fader to the recall
        // target, so the action records are skipped and their level
        // records carry the value.  Dim is kept as a flag without dimming
        // the saved levels a second time.
        let mut changed = Vec::new();
        // A saved block 5 state carries complete 32-byte slots. Apply every
        // chunk before the ordered pass; the order of the saved file is not
        // the client's chunk-0..7 sequence.
        {
            let mut block5 = self.block5.clone();
            for (key, value) in records {
                let Some((base, slot, chunk)) =
                    serialize::block5_chunk(self.device.as_device(), key)
                else {
                    continue;
                };
                let key = (base, slot);
                let mut buffer = block5.get(&key).copied().unwrap_or([0u8; 32]);
                let start = chunk as usize * 4;
                buffer[start..start + 4].copy_from_slice(value);
                block5.insert(key, buffer);
            }
            self.block5 = block5;
            self.block5_pending = [0u8; 32];
        self.snapshots = vec![None; 8];
        self.snapshot_current = 0;
        }
        // Apply the pair links first.  A split rewrites the mono pans hard
        // left/right; the saved pan and cell records must then win, whatever
        // order the file uses.  A pan edit also drops the per-cell routing
        // for that pair, so the pan records come before the level records to
        // keep the saved cell gains.
        let mut ordered: Vec<&Record> = records.iter().collect();
        ordered.sort_by_key(|(key, _)| load_rank(key));
        self.last_load_failure = None;
        self.typed_fallback_keys.clear();
        let current: std::collections::BTreeMap<Key, crate::record::Value> = if self.scene_apply
        {
            decode_records(&self.blob()).into_iter().collect()
        } else {
            std::collections::BTreeMap::new()
        };
        let previous = self.begin_action();
        self.batch_action = true;
        self.loading = true;
        for (key, value) in ordered {
            if *key == SEQUENCE_KEY {
                // The served state keeps the sequence it was loaded with.
                // A client uses it to decide whether the state is fresh; a
                // reset counter makes the first paint inconsistent.
                self.sequence = value_f32(value) as u32;
                continue;
            }
            if *key == SESSION_ID_KEY || crate::udp::is_session_record(key) {
                continue;
            }
            let property = key[0] as u16 | (key[1] as u16) << 8;
            if serialize::block5_chunk(self.device.as_device(), key).is_some() {
                continue;
            }
            if is_reset_command(key) {
                continue;
            }
            if is_level_action(key) {
                self.remember_extra(*key, *value);
                continue;
            }
            if derive_main
                && crate::state_map::cell_source_block(key).is_some()
                && key[1] == 0
            {
                // The Main row is a derived cache.  A typed document derives
                // it from the primary cells after the write pass.
                continue;
            }
            if self.scene_apply && current.get(key) == Some(value) {
                // A scene value equal to the live value is not a change.
                continue;
            }
            if self.scene_apply && !self.record_present(key) {
                // A channel or destination absent from the configuration is
                // retained, not written.
                continue;
            }
            self.current_key = Some(*key);
            if self.semantic_record(key, value) {
                if self.scene_apply && self.last_action_outcome != WriteOutcome::Acked {
                    self.last_load_failure = Some(*key);
                    break;
                }
                changed.push((*key, *value));
                continue;
            }
            if self.write(*key, *value) {
                changed.push((*key, *value));
            } else {
                // The model does not interpret this record.  Keep it
                // opaquely so the saved state is complete relative to the
                // client seed: the serializer does not emit it, but the
                // client still expects it.
                self.remember_extra(*key, *value);
            }
        }
        self.current_key = None;
        if !changed.is_empty() {
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.batch_action = false;
        let outcome = self.finish_action(previous);
        if outcome != WriteOutcome::Acked {
            let failed = self
                .last_load_failure
                .map(|key| format!("{key:02x?}"))
                .unwrap_or_else(|| "no record".to_string());
            log::warn!("state load device plan not acknowledged: {outcome:?} at {failed}");
        }
        self.loading = false;
        for (key, value) in records {
            let element = key[2] as u16 | (key[3] as u16) << 8;
            let property = key[0] as u16 | (key[1] as u16) << 8;
            if (element >> 12) & 0x7 == 3 && property == 0x001a {
                self.device.settings_mut().dim = value_f32(value) >= 0.5;
            }
            if (element >> 12) & 0x7 == 3 && property == 0x001f {
                self.device.settings_mut().recall_db = value_f32(value);
            }
        }
        // Keep every seed key the serializer does not produce.  Some are
        // recognized by the model but have no serialized record yet
        // (Control Room fields, out-of-range cells); others are still
        // uninterpreted.  The saved state must be a superset of the client
        // seed, so the client's view survives a restart even before every
        // field is decoded.
        let serialized: std::collections::HashSet<[u8; 4]> = decode_records(&self.blob())
                .into_iter()
                .map(|(key, _)| key)
                .collect();
        for (key, value) in records {
            if *key == SEQUENCE_KEY {
                // The served state keeps the sequence it was loaded with.
                // A client uses it to decide whether the state is fresh; a
                // reset counter makes the first paint inconsistent.
                self.sequence = value_f32(value) as u32;
                continue;
            }
            if *key == SESSION_ID_KEY || crate::udp::is_session_record(key) {
                continue;
            }
            if !serialized.contains(key) {
                self.remember_extra(*key, *value);
            }
        }
        // The state builder reads the three cell leaves directly.  A saved
        // state is a set of leaves, not a device topology, so the stored
        // value must win over any split-offset or paired-destination
        // projection at serialization time.  `write` already stored every
        // cell record above.
        // A hardware cell level write moves the Main display to the same
        // absolute value.  The saved Main cells are the final display and
        // must win over that side effect, whatever order the file uses.
        if derive_main {
            // The typed document does not replay the Main cache.  Derive the
            // display from the primary cells after the write pass.
            self.recompute_main_display();
        } else {
            for (key, value) in records {
                let Some(source_block) = crate::state_map::cell_source_block(key) else {
                    continue;
                };
                if key[1] != 0 || key[0] > 2 {
                    continue;
                }
                self.set_main_cell(source_block, key[2], key[0], value_f32(value));
            }
        }
        // The Main bus cells may have been applied before the assignment in
        // the saved order; send the final Main mix to the assigned pair now.
        self.apply_main_to_device();
        self.refresh_state();
        self.last_state = Some(decode_records(&self.blob()).into_iter().collect());
        self.generation = self.generation.wrapping_add(1);
        changed
    }

    /// Apply one record to the device.  Returns whether the parameter was
    /// understood.
    ///
    /// A strip field on a linked pair is a pair-wide value.  The host writes
    /// the same field to the partner channel (`model_setter` pair mirror).
    /// The full load and reset add the even-to-odd pass (`FUN_140009d10`
    /// with zero).  The odd side keeps its own value only for the per-channel
    /// fields: link, gain, phase and the group mask.
    fn write(&mut self, key: crate::record::Key, value: crate::record::Value) -> bool {
        if self.batch_action {
            let handled = self.write_record(key, value);
            self.mirror_linked_pair_field(key, value);
            self.note_typed_fallback(&key, handled);
            return handled;
        }
        let previous = self.begin_action();
        let handled = self.write_record(key, value);
        self.mirror_linked_pair_field(key, value);
        self.note_typed_fallback(&key, handled);
        let outcome = self.finish_action(previous);
        if outcome != WriteOutcome::Acked {
            log::warn!("record write not acknowledged: {outcome:?}");
        }
        handled
    }

    /// Record an output DSP or reference field that reached the legacy
    /// record path during a typed load.  Links, cells, faders, monitor
    /// records, labels and status records are not counted: they are action,
    /// name or status paths by design.
    fn note_typed_fallback(&mut self, key: &Key, handled: bool) {
        if !self.loading || !handled {
            return;
        }
        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let kind = key[3] & 0x0f;
        let block = (element >> 12) & 0x7;
        if kind == 0
            && block == 2
            && (property == 0x0004 || (0x0015..=0x002f).contains(&property))
        {
            self.typed_fallback_keys.push(*key);
        }
    }

    /// Mirror one strip field write to the partner channel of a linked pair.
    ///
    /// The mirror covers every strip field below `0x36` except link (`0x00`),
    /// gain (`0x05`), phase (`0x07`) and the group mask (`0x33`).  Gain is a
    /// per-channel preamp value on this model family.  Phase is per side.
    fn mirror_linked_pair_field(
        &mut self,
        key: crate::record::Key,
        value: crate::record::Value,
    ) {
        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let kind = key[3] & 0x7f;
        // Cell records and fader records are not strip writes.
        if kind == 0x40 || kind == 0x41 || kind == 0x42 {
            return;
        }
        if property == 0x0000
            || property == 0x0005
            || property == 0x0007
            || property == 0x0033
            || property >= 0x36
        {
            return;
        }
        let block = ((element >> 12) & 7) as u8;
        if block > 2 {
            return;
        }
        let raw = ((element >> 4) & 0xff) as usize;
        let channel = if block == serialize::BLOCK_SOURCE_OUTPUT {
            display_to_internal(self.device.as_device(), raw)
        } else {
            raw
        };
        // Reference levels are groups, not pair-wide leaves: inputs 5-8
        // share one code, the three line output pairs share one code, and
        // the Phones pair has its own.  The group transition writes every
        // member and the group register, so it replaces the pair mirror.
        if property == 0x0004
            && (block == serialize::BLOCK_SOURCE_OUTPUT
                || (block == serialize::BLOCK_SOURCE_INPUT
                    && (4..8).contains(&channel)))
        {
            self.mirror_reference_group(block, channel, value);
            return;
        }
        let linked = match block {
            serialize::BLOCK_SOURCE_INPUT => self.device.input_pair_linked(channel / 2),
            serialize::BLOCK_SOURCE_PLAYBACK => self.device.playback_linked(channel / 2),
            serialize::BLOCK_SOURCE_OUTPUT => self.device.output_linked(channel / 2),
            _ => false,
        };
        if !linked {
            return;
        }
        let partner = channel ^ 1;
        let wire_partner = if block == serialize::BLOCK_SOURCE_OUTPUT {
            let order = self.device.output_display_order();
            (internal_to_display(&order, partner / 2) * 2 + partner % 2) as u8
        } else {
            partner as u8
        };
        let partner_key =
            crate::state_map::channel_key(block, wire_partner, property, 0);
        let _ = self.write_record(partner_key, value);
    }

    /// Restore the reference groups from their persisted settings after a
    /// typed load.  Every group member and the group device register follow
    /// the group value.
    fn normalize_reference_groups(&mut self, groups: ReferenceGroupValues) {
        let profile = mixer_profile::for_device(self.device.as_device());
        if profile.model == "Fireface UC" {
            if let Some(code) = groups.line_in_ref {
                let _ = self.apply_reference_group(Family::Input, 0, code);
            }
            if let Some(code) = groups.line_out_ref {
                let _ = self.apply_reference_group(Family::Output, 2, code);
            }
            if let Some(code) = groups.phones_ref {
                let _ = self.apply_reference_group(Family::Output, 0, code);
            }
            return;
        }
        if profile.model != "Fireface UCX" {
            return;
        }
        let input_code = groups.line_in_ref_58.unwrap_or_else(|| {
            self.device
                .inputs()
                .get(4)
                .map(|input| input.ref_level)
                .unwrap_or(self.device.settings().line_in_ref_58)
        });
        let line_code = groups.line_out_ref.unwrap_or_else(|| {
            self.device
                .outputs()
                .get(2)
                .map(|output| output.ref_level as u16)
                .unwrap_or(self.device.settings().line_out_ref)
        });
        let phones_code = groups.phones_ref.unwrap_or_else(|| {
            self.device
                .outputs()
                .get(0)
                .map(|output| output.ref_level as u16)
                .unwrap_or(self.device.settings().phones_ref)
        });
        let _ = self.apply_reference_group(Family::Input, 4, input_code);
        let _ = self.apply_reference_group(Family::Output, 2, line_code);
        let _ = self.apply_reference_group(Family::Output, 0, phones_code);
    }

    /// Apply the persisted reference-group settings to the device before a
    /// typed load.  The fields are settings, not channel leaves; they are
    /// written through the same device operations the settings app uses.
    /// Settle the document's monitor assignments into the device settings
    /// model, without writing the device. The typed load's link pass runs
    /// before the records pass that writes block-3 assignments, and the
    /// monitor-pair test in the link law must judge a saved split against
    /// the chosen assignments, not against the settings carried over from
    /// the open (whose missing Main Out falls back to the factory pair).
    /// Values are internal pair numbers; -1 clears an assignment. Main Out
    /// is always assigned, so -1 there leaves the current model value.
    fn apply_monitor_assignments_to_settings(&mut self, mixer: &MixerState) {
        use crate::mixer_model::MonitorPath;
        let assignment = |kind: MonitorPath, index: u16| {
            mixer
                .monitor
                .paths
                .get(&PathId { kind, index })
                .and_then(|channel| channel.fields.get(&FieldId::MonitorAssignment))
                .map(value_number)
        };
        let order = self.device.output_display_order();
        let settings = self.device.settings_mut();
        if let Some(pair) = assignment(MonitorPath::Main, 0) {
            if pair >= 0.0 {
                settings.main_out = Some(pair as usize);
            }
        }
        if let Some(pair) = assignment(MonitorPath::MainB, 0) {
            settings.main_b_out = (pair >= 0.0).then_some(pair as usize);
        }
        let phones = [
            &mut settings.phones_out,
            &mut settings.phones_2_out,
            &mut settings.phones_3_out,
            &mut settings.phones_4_out,
        ];
        for (slot, assignment_slot) in phones.into_iter().enumerate() {
            if let Some(pair) = assignment(MonitorPath::Phones, slot as u16) {
                *assignment_slot = (pair >= 0.0).then_some(
                    internal_to_display(&order, pair as usize) * 2,
                );
            }
        }
    }

    fn apply_mixer_settings(&mut self, mixer: &MixerState) -> Result<(), String> {
        let mut change = serde_json::Map::new();
        let profile = mixer_profile::for_device(self.device.as_device());
        if profile.model == "Fireface UC" {
            if let Some(value) = setting_number(mixer, FieldId::LineInRef) {
                change.insert("line_in_ref".into(), serde_json::json!(value));
            }
        } else if let Some(value) = setting_number(mixer, FieldId::LineInRef_58) {
            change.insert("line_in_ref_58".into(), serde_json::json!(value));
        }
        if let Some(value) = setting_number(mixer, FieldId::LineOutRef) {
            change.insert("line_out_ref".into(), serde_json::json!(value));
        }
        if let Some(value) = setting_number(mixer, FieldId::PhonesRef) {
            change.insert("phones_ref".into(), serde_json::json!(value));
        }
        if change.is_empty() {
            return Ok(());
        }
        self.apply_audio(&serde_json::Value::Object(change))
            .map(|_| ())
    }

    /// The one reference-group transition.  A group has one code; the write
    /// updates the group device register and every member leaf and served
    /// field.  Live actions and loads both use this body.
    fn apply_reference_group(
        &mut self,
        family: Family,
        index: usize,
        code: u16,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let (targets, write): (std::ops::Range<usize>, Result<(), totalcontrol_core::Error>) =
            match (profile.model, family) {
                ("Fireface UCX", Family::Input) if (4..8).contains(&index) => {
                    (4..8, self.device.submit_now(WriteOp::LineInRef58(code)))
                }
                ("Fireface UC", Family::Input) if index < 8 => {
                    (0..8, self.device.submit_now(WriteOp::LineInRef(code)))
                }
                ("Fireface UCX", Family::Output) | ("Fireface UC", Family::Output)
                    if index < 2 =>
                {
                    (0..2, self.device.submit_now(WriteOp::PhonesRef(code)))
                }
                ("Fireface UCX", Family::Output) | ("Fireface UC", Family::Output)
                    if (2..8).contains(&index) =>
                {
                    (2..8, self.device.submit_now(WriteOp::LineOutRef(code)))
                }
                _ => return WriteOutcome::Rejected,
            };
        if let Err(error) = write {
            log::warn!("reference group write failed: {error}");
            return WriteOutcome::TimedOut;
        }
        self.store_reference_group(family, targets, code);
        WriteOutcome::Acked
    }

    /// Write one reference group to the model leaves and the served state.
    fn store_reference_group(
        &mut self,
        family: Family,
        targets: std::ops::Range<usize>,
        code: u16,
    ) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for target in targets {
            match family {
                Family::Input => {
                    if let Some(input) = self.device.inputs_mut().get_mut(target) {
                        input.ref_level = code;
                        input.level = InputLevel::from_code(code);
                    }
                    if let Some(id) =
                        mixer_projection::family_id(profile, Family::Input, target)
                    {
                        self.state
                            .channels
                            .entry(id)
                            .or_default()
                            .fields
                            .insert(
                                FieldId::ReferenceLevel,
                                FieldValue {
                                    value: Value::Number(code as f32),
                                    meta: ValueMeta::new(
                                        Authority::Device,
                                        Sync::InSync,
                                        Storage::Primary,
                                        Persistence::Snapshot,
                                    ),
                                },
                            );
                    }
                }
                Family::Output => {
                    if let Some(output) = self.device.outputs_mut().get_mut(target) {
                        output.ref_level = code as u8;
                        output.strip_level = code as f32;
                    }
                    if let Some(id) =
                        mixer_projection::output_id(self.device.as_device(), profile, target)
                    {
                        self.state
                            .channels
                            .entry(id)
                            .or_default()
                            .fields
                            .insert(
                                FieldId::ReferenceLevel,
                                FieldValue {
                                    value: Value::Number(code as f32),
                                    meta: ValueMeta::new(
                                        Authority::Device,
                                        Sync::InSync,
                                        Storage::Primary,
                                        Persistence::Snapshot,
                                    ),
                                },
                            );
                    }
                }
                _ => {}
            }
        }
    }

    /// Mirror one reference-level record to its whole device group.
    ///
    /// Decoded from `model_setter` for the UCX: a field `0x04` write to an
    /// input at or above 4 rewrites inputs 4..7, and a write to an output
    /// below 6 rewrites outputs 0..5.  The device registers are the shared
    /// groups `0x0407..0x0707`, `0x1208..0x1708` and the Phones pair
    /// `0x1808`/`0x1908`.
    fn mirror_reference_group(
        &mut self,
        block: u8,
        channel: usize,
        value: crate::record::Value,
    ) {
        let code = value_f32(&value).round().clamp(0.0, 4.0) as u16;
        let (family, index) = match block {
            serialize::BLOCK_SOURCE_INPUT if (4..8).contains(&channel) => {
                (Family::Input, channel)
            }
            serialize::BLOCK_SOURCE_OUTPUT if channel < 2 => (Family::Output, channel),
            serialize::BLOCK_SOURCE_OUTPUT if (2..8).contains(&channel) => {
                (Family::Output, channel)
            }
            _ => return,
        };
        let _ = self.apply_reference_group(family, index, code);
    }

    /// Whether a record addresses a channel that is present in the current
    /// configuration.  A record with no channel identity is present.
    fn record_present(&self, key: &Key) -> bool {
        if !self.scene_apply {
            return true;
        }
        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let kind = key[3] & 0x7f;
        let profile = mixer_profile::for_device(self.device.as_device());
        if kind == 0x42 {
            let display = (element & 0xff) as usize;
            let internal = display_to_internal(self.device.as_device(), display);
            return mixer_projection::output_id(self.device.as_device(), profile, internal)
                .map(|id| self.present_signature.contains(&id))
                .unwrap_or(true);
        }
        if kind == 0x40 || kind == 0x41 {
            let block = kind & 1;
            let source = (element & 0xff) as usize;
            let source_id = if block == serialize::BLOCK_SOURCE_INPUT {
                mixer_projection::family_id(profile, Family::Input, source)
            } else {
                mixer_projection::family_id(profile, Family::Playback, source)
            };
            if source_id
                .map(|id| !self.present_signature.contains(&id))
                .unwrap_or(false)
            {
                return false;
            }
            let destination = (property >> 8) as usize;
            if destination >= HARDWARE_DESTINATION_BASE {
                let internal =
                    display_to_internal(self.device.as_device(), destination - HARDWARE_DESTINATION_BASE);
                if let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, internal) {
                    if !self.present_signature.contains(&id) {
                        return false;
                    }
                }
            }
            return true;
        }
        if kind <= 2 {
            let block = ((element >> 12) & 0x7) as u8;
            let channel = ((element >> 4) & 0xff) as usize;
            let id = match block {
                serialize::BLOCK_SOURCE_INPUT => {
                    mixer_projection::family_id(profile, Family::Input, channel)
                }
                serialize::BLOCK_SOURCE_PLAYBACK => {
                    mixer_projection::family_id(profile, Family::Playback, channel)
                }
                serialize::BLOCK_SOURCE_OUTPUT => {
                    let internal = display_to_internal(self.device.as_device(), channel);
                    mixer_projection::output_id(self.device.as_device(), profile, internal)
                }
                _ => return true,
            };
            return id
                .map(|id| self.present_signature.contains(&id))
                .unwrap_or(true);
        }
        true
    }

    /// The fader property-2 mask of the host group model for one channel.
    fn model_fader_mask(&self, id: crate::mixer_model::ChannelId) -> u32 {
        let mut mask = 0;
        for group in 0..crate::groups::GROUP_COUNT {
            if self
                .groups
                .members(crate::groups::GroupKind::Fader, group)
                .contains(&id)
            {
                mask |= crate::groups::fader_group_bit(group);
            }
        }
        if self.groups.global_enabled() && self.groups.global_members().contains(&id) {
            mask |= crate::groups::FREE_FADER_BIT;
        }
        mask
    }

    /// Every served group bit for one channel: mute bits 1..4, solo
    /// bits 7..10, fader bits 12..15 and the free bit 16.  Membership
    /// is host state; clients read the bits from the served masks.
    fn model_group_mask(&self, id: crate::mixer_model::ChannelId) -> u32 {
        let mut mask = self.model_fader_mask(id);
        for group in 0..crate::groups::GROUP_COUNT {
            if self
                .groups
                .members(crate::groups::GroupKind::Mute, group)
                .contains(&id)
            {
                mask |= 1u32 << (group + 1);
            }
            if self
                .groups
                .members(crate::groups::GroupKind::Solo, group)
                .contains(&id)
            {
                mask |= 1u32 << (group + 7);
            }
        }
        mask
    }

    /// The fader property-2 mask of one output channel.
    fn output_fader_mask(&self, index: usize) -> u32 {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
            return 0;
        };
        let leaf = self
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::OutputFaderProperty))
            .and_then(|field| match field.value {
                Value::Number(number) => Some(number.round() as i64 as u32),
                _ => None,
            })
            .unwrap_or(0);
        (leaf & crate::groups::FADER_GROUP_MASK) | self.model_group_mask(id)
    }

    /// The fader property-2 mask of one input or playback cell.
    fn cell_fader_mask(&self, source_block: u8, source: usize, dest: usize) -> u32 {
        let flags = self.cell(source_block, source, dest).flags;
        (flags.round() as i64 as u32) & crate::groups::FADER_GROUP_MASK
    }

    /// Whether a candidate cell follows the moved cell.
    ///
    /// A stored group follows when both masks share its bit.  The free group
    /// follows when both have bit 16, unless the candidate belongs to an
    /// enabled stored group.
    fn fader_follows(moved: u32, candidate: u32, enabled_stored: u32) -> bool {
        // A stored group moves members only while its enable leaf is on:
        // the fan-out overlap test reads the group table entry the enable
        // write installs.  Verified: with the enable off, a member level
        // write moves no other member in the reference.
        if candidate & moved & enabled_stored & 0xf000 != 0 {
            return true;
        }
        moved & crate::groups::FREE_FADER_BIT != 0
            && candidate & crate::groups::FREE_FADER_BIT != 0
            && candidate & enabled_stored == 0
    }

    /// The `GroupFader` law.  Move every other member of a fader group by the
    /// same dB delta.
    ///
    /// The host reads the moved cell's own property-2 mask and moves the
    /// cells whose mask shares a selected group bit.  The stored-group enable
    /// flags only exclude their members from the free group; the free group
    /// is the shift-click group.  A Group row flag or membership change does
    /// not move a fader; the Cell reconcile calls this body when a fader cell
    /// moves.
    fn group_fader_law(
        &mut self,
        family: Family,
        source_block: u8,
        source: usize,
        dest: usize,
        delta: f32,
        written_old: f32,
    ) {
        if self.group_fanout
            || self.loading
            || self.scene_apply
            || delta.abs() < 0.001
        {
            return;
        }
        let source_model = self
            .model_channel_id(source_block, source)
            .map(|id| self.model_fader_mask(id))
            .unwrap_or(0);
        let moved_mask = match family {
            Family::Output => self.output_fader_mask(source),
            Family::Input | Family::Playback => {
                self.cell_fader_mask(source_block, source, dest) | source_model
            }
        };
        if moved_mask == 0 {
            return;
        }
        let enabled_stored = self.groups.enabled_fader_mask();
        let destinations = HARDWARE_DESTINATION_BASE + self.device.outputs().len();
        self.group_fanout = true;
        match family {
            Family::Input | Family::Playback => {
                // The fan-out scan covers every source, inputs and
                // playbacks alike; a playback member moves on an input
                // write and vice versa.
                let written_block = source_block;
                let written_linked = self.source_linked(written_block, source);
                let mut moved: Vec<(u8, usize)> = Vec::new();
                for (member_family, block, count) in [
                    (Family::Input, serialize::BLOCK_SOURCE_INPUT, self.device.inputs().len()),
                    (
                        Family::Playback,
                        serialize::BLOCK_SOURCE_PLAYBACK,
                        self.device.playbacks().len(),
                    ),
                ] {
                    for index in 0..count {
                        let written = block == written_block && index == source;
                        let written_partner = block == written_block
                            && written_linked
                            && index == (source ^ 1);
                        if written || written_partner {
                            continue;
                        }
                        let index_model = self
                            .model_channel_id(block, index)
                            .map(|id| self.model_fader_mask(id))
                            .unwrap_or(0);
                        for target in 0..destinations {
                            // The host group model is row-scoped: it applies to
                            // the moved destination.  A leaf mask is per cell and
                            // applies wherever the client wrote it.
                            let model = if target == dest { index_model } else { 0 };
                            let candidate =
                                self.cell_fader_mask(block, index, target) | model;
                            if !Self::fader_follows(moved_mask, candidate, enabled_stored) {
                                continue;
                            }
                            let cell = self.cell(block, index, target);
                            let old = cell.level;
                            // The fan-out delta moves every member cell,
                            // silent ones included.  A routed member
                            // (old > -130) with a large positive delta takes
                            // the reference exception: subtract
                            // (-65 - written_old) from the plain delta move.
                            let mut new_level = old + delta;
                            if old > -130.0 && delta > 130.0 {
                                new_level -= -65.0 - written_old;
                            }
                            self.set_cell(block, index, target, new_level, cell.pan, cell.flags);
                            self.sync_cell(member_family, index, target);
                            moved.push((block, index));
                        }
                    }
                }
                // The reference re-derives each moved source's Main row.
                for (block, index) in moved {
                    self.recompute_main_source(block, index);
                }
            }
            Family::Output => {
                for index in 0..self.device.outputs().len() {
                    if index == source
                        || (self.device.output_linked(index / 2) && index % 2 == 1)
                    {
                        continue;
                    }
                    let candidate = self.output_fader_mask(index);
                    if !Self::fader_follows(moved_mask, candidate, enabled_stored) {
                        continue;
                    }
                    let old = self
                        .output_number(index, FieldId::OutputFaderLevel)
                        .unwrap_or(-300.0);
                    if old <= -299.0 {
                        continue;
                    }
                    self.set_output_number(
                        index,
                        FieldId::OutputFaderLevel,
                        old + delta,
                    );
                }
            }
        }
        self.group_fanout = false;
    }

    /// The `GroupSolo` law.  Apply a solo flag to the other members of an
    /// enabled solo group at the same destination.  The written cell supplies
    /// the current submix.  A Group row flag or membership change does not
    /// write a solo cell; the Cell flags store calls this body when the
    /// written cell carries a group mask.
    fn group_solo_law(
        &mut self,
        source_block: u8,
        source: usize,
        dest: usize,
        flags: f32,
    ) {
        if self.solo_group_fanout || self.loading || self.scene_apply {
            return;
        }
        let Some(moved) = self.model_channel_id(source_block, source) else {
            return;
        };
        // Only the enabled solo groups that contain the written cell
        // fan out; another group's members are not this group's
        // members.
        let mut members = std::collections::BTreeSet::new();
        for group in 0..crate::groups::GROUP_COUNT {
            if self.groups.flag(crate::groups::GroupKind::Solo, group)
                && self
                    .groups
                    .members(crate::groups::GroupKind::Solo, group)
                    .contains(&moved)
            {
                members.extend(
                    self.groups
                        .members(crate::groups::GroupKind::Solo, group)
                        .iter()
                        .copied(),
                );
            }
        }
        if members.is_empty() {
            return;
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        let block = if moved.family == Family::Input {
            serialize::BLOCK_SOURCE_INPUT
        } else {
            serialize::BLOCK_SOURCE_PLAYBACK
        };
        let count = if moved.family == Family::Input {
            self.device.inputs().len()
        } else {
            self.device.playbacks().len()
        };
        let solo = flags.round() as i64 & 0x40;
        self.solo_group_fanout = true;
        for id in members {
            if id == moved || id.family != moved.family {
                continue;
            }
            let Some(index) = (0..count).find(|&index| {
                mixer_projection::family_id(profile, moved.family, index) == Some(id)
            }) else {
                continue;
            };
            if self.source_linked(block, index) && index % 2 == 1 {
                continue;
            }
            let current = self.cell(block, index, dest).flags;
            let next = ((current.round() as i64 & !0x40) | solo) as f32;
            if next == current {
                continue;
            }
            let key = crate::state_map::cell_key(
                index as u8,
                dest as u8,
                2,
                block,
            );
            self.write_record(key, f32_value(next));
        }
        self.solo_group_fanout = false;
    }

    /// Apply one mixer-cell record through the compiled Cell row.
    fn run_cell_laws(
        &mut self,
        source_block: u8,
        source: usize,
        dest: usize,
        field: u16,
        number: f32,
    ) -> bool {
        let row = match resolve(TransitionKind::Cell, Direction::Any, LawContext::ANY) {
            Ok(row) => row,
            Err(error) => {
                log::warn!("cell law row is missing: {error:?}");
                return false;
            }
        };
        let order = match compile_row(row) {
            Ok(order) => order,
            Err(error) => {
                log::warn!("cell law row does not compile: {error:?}");
                return false;
            }
        };
        // The Cell transaction records the previous value of every touched
        // cell, runs the compiled laws, then validates the typed change set
        // against the row's declared writes.
        let previous_undo = self.cell_undo.take();
        self.cell_undo = Some(std::collections::BTreeMap::new());
        let mut handled = false;
        let mut continuation: Option<CellLawContext> = None;
        for law in order {
            match law {
                LawId::SoloPflExclusive => {
                    if field == 2 {
                        self.solo_pfl_exclusive_cell_law(
                            source_block,
                            source,
                            dest,
                            number,
                        );
                    }
                }
                LawId::CellLevelStore if field == 0 => {
                    let outcome =
                        self.cell_store_law(source_block, source, dest, field, number);
                    handled = outcome.handled;
                    continuation = outcome.continuation;
                }
                LawId::CellPanStore if field == 1 => {
                    let outcome =
                        self.cell_store_law(source_block, source, dest, field, number);
                    handled = outcome.handled;
                    continuation = outcome.continuation;
                }
                LawId::CellFlagsStore if field == 2 => {
                    let outcome =
                        self.cell_store_law(source_block, source, dest, field, number);
                    handled = outcome.handled;
                    continuation = outcome.continuation;
                }
                LawId::GroupSolo => {
                    if field == 2 {
                        if let Some(context) = &continuation {
                            self.group_solo_law(
                                context.source_block,
                                context.source,
                                context.dest,
                                context.number,
                            );
                        }
                    }
                }
                LawId::MirrorLinkedSource => {
                    if let Some(context) = &continuation {
                        self.cell_mirror_linked_source_law(context);
                    }
                }
                LawId::MainScan => {
                    if let Some(context) = &continuation {
                        self.cell_main_scan_law(context);
                    }
                }
                LawId::MainMirror => {
                    if let Some(context) = &continuation {
                        self.cell_main_mirror_law(context);
                    }
                }
                LawId::MainSend => {
                    if let Some(context) = &continuation {
                        self.cell_main_send_law(context);
                    }
                }
                LawId::CellReconcile => {
                    self.cell_reconcile_law(continuation.as_ref());
                }
                LawId::GroupFader => {
                    if field == 0 {
                        if let Some(context) = &continuation {
                            if let Some(old) = context.fader_old {
                                let family = if context.source_block
                                    == serialize::BLOCK_SOURCE_INPUT
                                {
                                    Family::Input
                                } else {
                                    Family::Playback
                                };
                                self.group_fader_law(
                                    family,
                                    context.source_block,
                                    context.source,
                                    context.dest,
                                    context.number - old,
                                    old,
                                );
                            }
                        }
                    }
                }
                LawId::CellLevelStore
                | LawId::CellPanStore
                | LawId::CellFlagsStore => {}
                other => {
                    log::warn!("cell row contains an unsupported law: {other:?}");
                }
            }
        }
        let undo = self.cell_undo.take().unwrap_or_default();
        self.cell_undo = previous_undo;
        let changes = self.cell_change_set(&undo);
        if let Err(error) = changes.validate(row) {
            log::warn!("cell transaction wrote outside its row: {error:?}");
            for (key, before) in &undo {
                match before {
                    Some(value) => {
                        self.cells.insert(*key, *value);
                    }
                    None => {
                        self.cells.remove(key);
                    }
                }
            }
            return false;
        }
        log::trace!("cell transition: {} changed address(es)", changes.len());
        handled
    }

    /// The `MirrorLinkedSource` law.  A linked source pair keeps the hidden
    /// odd cell equal to the addressed even cell at a linked destination.
    fn cell_mirror_linked_source_law(&mut self, context: &CellLawContext) {
        // The pair mirror copies the even cell's leaves to the odd member
        // while the pair is linked.  Level and pan mirror only at a linked
        // destination (a split destination feeds per side); the flags
        // leaf mirrors at every destination (verified: a solo bit written
        // on the even member at a split destination appears on the odd
        // member after a later split).
        if context.field > 2 || !context.linked {
            return;
        }
        if context.split && context.field < 2 {
            return;
        }
        let even = self.cell(
            context.source_block,
            context.source & !1,
            context.dest,
        );
        self.set_cell(
            context.source_block,
            context.source | 1,
            context.dest,
            even.level,
            even.pan,
            even.flags,
        );
        if context.dest == 0 {
            // The Main row has no typed-cell sync (sync_cell skips it);
            // mirror the flags leaf into the typed Main cell directly.
            self.set_main_cell_silent(
                context.source_block,
                (context.source | 1) as u8,
                2,
                even.flags,
            );
            return;
        }
        // The typed odd cell must follow the mirrored backend cell; the
        // cell reconcile that follows only syncs the written indexes.
        let family = match context.source_block {
            serialize::BLOCK_SOURCE_INPUT => Family::Input,
            serialize::BLOCK_SOURCE_PLAYBACK => Family::Playback,
            _ => return,
        };
        self.sync_cell(family, (context.source | 1) as usize, context.dest);
    }

    /// The `MainScan` law.  A hardware level or pan write rebuilds the
    /// derived Main display through the shared `cell_helper_a` projection.
    fn cell_main_scan_law(&mut self, context: &CellLawContext) {
        if context.field > 1 || context.dest < HARDWARE_DESTINATION_BASE || self.loading {
            return;
        }
        let main_source = if context.linked {
            context.source & !1
        } else {
            context.source
        };
        // `cell_helper_a` always recomputes the display from the scanned
        // cell leaves.  The write itself never assigns the display value; a
        // first routing is a `cell_followup` send move, not a Main write.
        self.recompute_main_source(context.source_block, main_source);
    }

    /// The `MainMirror` law.  The hidden odd Main row follows the even row of
    /// a linked source pair.
    fn cell_main_mirror_law(&mut self, context: &CellLawContext) {
        if context.field > 1 || context.dest < HARDWARE_DESTINATION_BASE || self.loading {
            return;
        }
        if !context.linked {
            return;
        }
        let main_source = context.source & !1;
        let level = self.main_cell(context.source_block, main_source as u8, 0);
        let pan = self.main_cell(context.source_block, main_source as u8, 1);
        self.set_main_cell_silent(
            context.source_block,
            (main_source + 1) as u8,
            0,
            level,
        );
        self.set_main_cell_silent(
            context.source_block,
            (main_source + 1) as u8,
            1,
            pan,
        );
    }

    /// The `MainSend` law.  The Main bus of the written source is sent to the
    /// assigned Main Out pair.
    fn cell_main_send_law(&mut self, context: &CellLawContext) {
        if context.field > 1 || context.dest < HARDWARE_DESTINATION_BASE || self.loading {
            return;
        }
        let main_source = if context.linked {
            context.source & !1
        } else {
            context.source
        };
        self.apply_main_source(context.source_block, main_source);
    }

    /// The `CellReconcile` law.  Confirm the written leaves and fan out a
    /// level delta to an enabled fader group after the Main laws have run.
    fn cell_reconcile_law(&mut self, context: Option<&CellLawContext>) {
        let Some(context) = context else {
            return;
        };
        let family = if context.source_block == serialize::BLOCK_SOURCE_INPUT {
            Family::Input
        } else {
            Family::Playback
        };
        for &index in &context.source_indexes {
            self.confirm_cell(family, index, context.dest, context.field as u8, context.number);
            self.sync_cell(family, index, context.dest);
        }
    }

    /// The Cell row's level/pan/flags body.
    ///
    /// Only `run_cell_laws` calls this.  A direct action never reaches the
    /// cell store without resolving and compiling the Cell row first.
    fn cell_store_law(
        &mut self,
        source_block: u8,
        source: usize,
        dest: usize,
        field: u16,
        number: f32,
    ) -> CellStoreOutcome {
        // A mixer cell addresses one mono source and one mono output
        // channel.  The source block in the kind byte selects hardware
        // input or software playback; a linked pair is addressed by its
        // even base channel and stands for both channels.
        let Some(mut channel) = self.source(source_block, source) else {
            return CellStoreOutcome {
                handled: false,
                continuation: None,
            };
        };
        let linked = match channel {
            ChannelId::Input(i) => self.device.input_pair_linked(i / 2),
            ChannelId::Playback(i) => self.device.playback_linked(i / 2),
            ChannelId::Output(_) => false,
        };
        let mut muted = self.source_muted(channel);
        // A linked pair is addressed by its even base channel.  The odd side
        // becomes a real address again when the destination is split: there
        // the even source feeds the left side and the odd source the right.
        let split_destination = dest >= HARDWARE_DESTINATION_BASE && {
            let output = display_to_internal(self.device.as_device(), dest - HARDWARE_DESTINATION_BASE);
            !self.device.output_linked(output / 2)
        };
        // At a linked destination the reference setter stores an
        // odd-member write on the even member's cell: the odd column is
        // hidden state the pair mirror owns.  Verified for level and pan
        // writes on joined input and playback pairs (2026-12-10).
        let source = if linked && source % 2 == 1 && !split_destination {
            let base = source & !1;
            if let Some(base_channel) = self.source(source_block, base) {
                channel = base_channel;
                muted = self.source_muted(channel);
            }
            base
        } else {
            source
        };
        // Destination 0 is the Main bus; it is a separate destination and
        // does not change the assigned pair's own cells.
        if dest < HARDWARE_DESTINATION_BASE {
            if field > 2 {
                return CellStoreOutcome {
                    handled: false,
                    continuation: None,
                };
            }
            if field == 0 {
                // The Main cell is the display of the source fader.  A
                // Main write to an unrouted source returns the cell to
                // the block default; a routed source shifts every routed
                // destination by the same dB delta.
                if !self.source_is_routed(source_block, source) {
                    let main_source = if linked { source & !1 } else { source };
                    self.set_main_cell(
                        source_block,
                        main_source as u8,
                        0,
                        Self::main_default(source_block, 0),
                    );
                    self.confirm_derived();
                    return CellStoreOutcome {
                        handled: true,
                        continuation: None,
                    };
                }
                let old = self.main_cell(source_block, source as u8, 0);
                self.apply_main_delta(channel, number - old);
            }
            if field == 1 {
                if !self.source_is_routed(source_block, source) {
                    // The Main pan of an unrouted source has no cell to
                    // shift.  `cell_helper_a` would leave row 0 at the
                    // default, which the reset path already holds.
                    return CellStoreOutcome {
                        handled: true,
                        continuation: None,
                    };
                }
                let old = self.main_cell(source_block, source as u8, 1);
                self.apply_main_pan(channel, number - old);
                // The sends carry the shifted pan; the display settles to
                // the mean of the shifted cells.  The mean differs from the
                // written value when a send clamps or does not contribute.
                if linked {
                    self.recompute_main_pair(source_block, source & !1);
                } else {
                    self.recompute_main_source(source_block, source);
                }
                self.confirm_derived();
                return CellStoreOutcome {
                    handled: true,
                    continuation: None,
                };
            }
            // A Main level write shifts the sends and then re-derives both
            // display leaves: the level is the new scan maximum and the pan
            // is the new scan mean.  A flags write (solo) is stored on the
            // Main row directly.
            if field == 0 {
                if linked {
                    self.recompute_main_pair(source_block, source & !1);
                } else {
                    self.recompute_main_source(source_block, source);
                }
                // A client Main write is part of the action delta.  The
                // derived recompute marks its leaves silent; a direct write
                // serves them visibly.
                let base = if linked { source & !1 } else { source };
                for src in [base, base ^ 1] {
                    if src >= self.device.inputs().len()
                        && source_block == serialize::BLOCK_SOURCE_INPUT
                    {
                        continue;
                    }
                    if src >= self.device.playbacks().len()
                        && source_block == serialize::BLOCK_SOURCE_PLAYBACK
                    {
                        continue;
                    }
                    for field in [0u8, 1u8] {
                        self.suppress_delta.remove(&crate::state_map::cell_key(
                            src as u8,
                            0,
                            field,
                            source_block,
                        ));
                    }
                }
                self.apply_main_source(source_block, source);
            } else {
                self.set_main_cell(source_block, source as u8, field as u8, number);
                // A linked pair's Main flags mirror to the odd member at
                // write time; the mirror laws do not run for Main-row
                // writes (no continuation), so do it here.
                if linked && source % 2 == 0 {
                    self.set_main_cell_silent(
                        source_block,
                        (source | 1) as u8,
                        field as u8,
                        number,
                    );
                }
            }
            self.confirm_derived();
            return CellStoreOutcome {
                handled: true,
                continuation: None,
            };
        }
        // The hardware output pairs start at destination 2, so pair `p`
        // channel `s` is `2 + 2p + s`.
        let output = display_to_internal(self.device.as_device(), dest - HARDWARE_DESTINATION_BASE);
        let pair = output / 2;
        let side = output % 2;
        let block = self.device.matrix_blocks_for_pair(pair)[side];
        let split = !self.device.output_linked(pair);
        // A linked source pair writes both of its channels; an unlinked
        // source writes the addressed channel only.
        let mut sources = vec![channel];
        if linked {
            sources = match channel {
                ChannelId::Input(i) => {
                    vec![ChannelId::Input(i & !1), ChannelId::Input(i | 1)]
                }
                ChannelId::Playback(i) => {
                    vec![ChannelId::Playback(i & !1), ChannelId::Playback(i | 1)]
                }
                ChannelId::Output(_) => sources,
            };
        }
        // A linked source pair is served as one base column.  A split
        // destination stores both sides under that base: the even cell at
        // the left row and the same base cell at the right row.  The wire
        // key always names the base source.  The device write still targets
        // the side's physical source (`model_setter` writes the addressed
        // cell; the split fader write selects the side).
        let store_sources: Vec<ChannelId> = if linked {
            vec![match channel {
                ChannelId::Input(index) => ChannelId::Input(index & !1),
                ChannelId::Playback(index) => ChannelId::Playback(index & !1),
                ChannelId::Output(index) => ChannelId::Output(index & !1),
            }]
        } else {
            vec![channel]
        };
        let source_indexes: Vec<usize> = store_sources
            .iter()
            .filter_map(|target| match target {
                ChannelId::Input(index) | ChannelId::Playback(index) => Some(*index),
                ChannelId::Output(_) => None,
            })
            .collect();
        // A hardware send writes only its own cell.  The Main display
        // moves only on a Main cell write or on a reset.
        let fader_old = if field == 0 {
            Some(self.cell(source_block, source, dest).level)
        } else {
            None
        };
        let handled = match field {
            0 => {
                // A split destination shows a linked source pair with
                // the +6.02 dB display offset; the device gain is the
                // value without it.  A mono source shows the actual
                // per-block matrix level.
                // The fader minimum is -64.9 dB. A write at -65 dB or
                // below removes the routing; the off record is -300.
                // The device clamps a fader at 2.0 (+6.02 dB), so the
                // displayed leaf is clamped with the gain; a saved level
                // above the range otherwise fails the plan read-back.
                let (computed_gain, computed_level) = if number <= -65.0 {
                    (0.0, number)
                } else {
                    let gain_db = if split && linked {
                        number - 6.02
                    } else {
                        number
                    };
                    let gain = db_to_linear(gain_db).clamp(0.0, 2.0);
                    let level = if gain_db > 6.0206 {
                        if split && linked {
                            linear_to_db(gain) + 6.02
                        } else {
                            linear_to_db(gain)
                        }
                    } else {
                        number
                    };
                    (gain, level)
                };
                let gain = computed_gain;
                let level = computed_level;
                if !muted {
                    if !split {
                        // A linked output pair has one pair-level send.
                        for target in &sources {
                            self.emit(WriteOp::PairVolume {
                                channel: *target,
                                pair,
                                gain,
                            });
                        }
                    } else {
                        // A split output pair has one cell per side.  A
                        // linked source pair puts the even source on the
                        // left side and the odd source on the right side;
                        // the addressed cell writes only its own side.
                        let target = if linked {
                            Self::source_for_destination_side(channel, side)
                        } else {
                            channel
                        };
                        self.emit(WriteOp::MatrixCell {
                            channel: target,
                            block,
                            gain,
                        });
                        self.emit(WriteOp::SplitSourceFader {
                            channel: target,
                            block,
                            gain,
                        });
                    }
                }
                for &index in &source_indexes {
                    let materialised = self.cell_displayed(source_block, index, dest);
                    let cell = self.cell_mut(source_block, index, dest);
                    cell.level = level;
                    cell.materialised = materialised;
                }
                true
            }
            1 => {
                let balance = (number * 100.0).round().clamp(-100.0, 100.0) as i8;
                if !muted && self.device.output_linked(pair) {
                    for target in &sources {
                        self.emit(WriteOp::PairPan {
                            channel: *target,
                            pair,
                            pan: balance,
                        });
                    }
                }
                // A split destination's cell pan is a stored value only.
                // The side is the pan; TMFX writes no device cell for it.
                for &index in &source_indexes {
                    let materialised = self.cell_displayed(source_block, index, dest);
                    let cell = self.cell_mut(source_block, index, dest);
                    cell.pan = number;
                    cell.materialised = materialised;
                }
                true
            }
            2 => {
                // Cell property 2 is a bitmask; bit 6 is Solo.  Solo is
                // scoped to the destination pair (submix).  Bits 12..15
                // are the stored fader groups and bit 16 is the free
                // group.  The key's high property byte is the selected
                // submix, carried on every fader click.
                let bits = number.round() as i64 as u32;
                let on = (bits & 0x40) != 0;
                self.emit(WriteOp::Solo {
                    channel,
                    pair,
                    on,
                });
                for &index in &source_indexes {
                    let materialised = self.cell_displayed(source_block, index, dest);
                    let cell = self.cell_mut(source_block, index, dest);
                    cell.flags = number;
                    cell.materialised = materialised;
                }
                // The cell carries the mask per source and destination.
                // A plain click leaves it unchanged; a Groups card edit
                // writes the new mask here.  A cell click does not select
                // a submix; only an output fader does.  The GroupSolo law
                // fans the written bit out after this store.
                true
            }
            _ => false,
        };
        let continuation = if handled {
            Some(CellLawContext {
                source_block,
                source,
                dest,
                field,
                number,
                linked,
                split,
                fader_old,
                source_indexes,
            })
        } else {
            None
        };
        CellStoreOutcome {
            handled,
            continuation,
        }
    }

    /// The body of [`Self::write`], without the linked-pair mirror.
    fn write_record(&mut self, key: crate::record::Key, value: crate::record::Value) -> bool {
        use crate::record::value_f32;

        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let kind = key[3] & 0x7f;
        let number = value_f32(&value);
        if kind == 0x42 {
            let channel = display_to_internal(self.device.as_device(), (element & 0xff) as usize);
            // The client carries the selected submix in the property high
            // byte; only the low byte is the field (0 level, 1 pan).
            let field = property & 0xff;
            match field {
                0 => {
                    let outcome = self.set_output_number(
                        channel,
                        FieldId::OutputFaderLevel,
                        number,
                    );
                    self.last_action_outcome = outcome;
                    outcome == WriteOutcome::Acked
                }
                1 => {
                    let outcome = self.set_output_number(
                        channel,
                        FieldId::OutputFaderBalance,
                        number,
                    );
                    self.last_action_outcome = outcome;
                    outcome == WriteOutcome::Acked
                }
                2 => {
                    let profile = mixer_profile::for_device(self.device.as_device());
                    let Some(id) =
                        mixer_projection::output_id(self.device.as_device(), profile, channel)
                    else {
                        return false;
                    };
                    // Fader property 2 carries the group mask: bits 12..15
                    // are Fader Groups 1..4 and bit 16 is the free/quick
                    // group.  The same record carries the selected submix in
                    // the key's high property byte.  A click on an output
                    // fader selects that output's destination.  A state load
                    // and a scene apply replay the stored leaf and do not
                    // change the group or the selection.
                    let mask = number.round() as i64 as u32
                        & crate::groups::FADER_GROUP_MASK;
                    self.apply_fader_mask(id, mask);
                    self.set_current_submix((property >> 8) as u8);
                    self.state.channels.entry(id).or_default().fields.insert(
                        FieldId::OutputFaderProperty,
                        FieldValue {
                            value: Value::Number(number),
                            meta: ValueMeta::new(
                                Authority::Host,
                                Sync::InSync,
                                Storage::Primary,
                                Persistence::Snapshot,
                            ),
                        },
                    );
                    true
                }
                _ => false,
            }
        } else if let Some(source_block) = crate::state_map::cell_source_block(&key) {
            let source = (element & 0xff) as usize;
            let dest = (property >> 8) as usize;
            let field = property & 0xff;
            self.run_cell_laws(source_block, source, dest, field, number)
        } else {
            let block = ((element >> 12) & 0x7) as u8;
            if block == 3 {
                return self.write_monitor(property, number);
            }
            if block == 5 {
                // A name chunk updates the slot buffer; chunk 7 commits it.
                if let Some((base, slot, chunk)) =
                    serialize::block5_chunk(self.device.as_device(), &key)
                {
                    self.write_block5_chunk(base, slot, chunk, value);
                    return true;
                }
                // Block 5 properties 0x0005 and 0x0006 are Reset Mix
                // commands, not stored table values.  The preset actions are
                // consumed: store copies the live effects into the pool,
                // recall applies a pool slot, factory applies the static
                // table.  The action record itself is never state.
                return match property {
                    // Undo: the host runs its undo stack (CLIENT-SPEC §6).
                    0x0000 => self.journal_undo_inner().is_ok(),
                    0x0005 => self.run_reset(number),
                    0x0007 => self.store_snapshot(number),
                    0x0008 => self.recall_snapshot(number),
                    0x0006 => {
                        if self.device.submit_now(WriteOp::ResetNames).is_ok() {
                            self.clear_user_labels();
                            true
                        } else {
                            false
                        }
                    }
                    0x000a => {
                        self.recall_preset(number);
                        true
                    }
                    0x000b => {
                        self.store_preset(number);
                        true
                    }
                    0x000c => {
                        self.factory_preset(number);
                        true
                    }
                    // Decoded TMFX mapping: 0x000e stores (zero-based
                    // slot), 0x000f recalls (zero-based slot).
                    0x000e => self.store_layout(number + 1.0),
                    0x000f => self.recall_layout(number),
                    _ => false,
                };
            }
            let raw = ((element >> 4) & 0xff) as usize;
            let channel = if block == 2 {
                display_to_internal(self.device.as_device(), raw)
            } else {
                raw
            };
            let Some(id) = self.channel(block, channel) else {
                return false;
            };
            // A channel name record is four 4-byte chunks.  The label is
            // host-owned; it is stored as text and served from the name
            // buffer, not as an opaque record.
            if self.write_name_chunk(block, channel, property, value) {
                return true;
            }
            // A hazard write needs a known device state.  The bulk load runs
            // after the device is open and projected; this gate covers a
            // reconnect or an unread device.
            let family = match block {
                0 => Some(Family::Input),
                1 => Some(Family::Playback),
                2 => Some(Family::Output),
                _ => None,
            };
            if let Some(family) = family {
                if let Some(field_id) = crate::remote_map::channel_field(family, property) {
                    if crate::mixer_model::hazard(field_id) != Hazard::None
                        && !self.device_state_known
                    {
                        return false;
                    }
                }
            }
            // Gain is a physical hazard: clamp the saved value to the target
            // profile bound before it reaches the device and the model.
            let number = if block == 0 && property == 0x0005 {
                match self.input_gain_range(channel) {
                    Some((_, max)) => number.round().clamp(0.0, max),
                    None => return false,
                }
            } else {
                number
            };
            let on = number >= 0.5;
            if property == 0x0000 {
                if block <= 2 {
                    self.write_link(block, channel, on);
                    return true;
                }
            } else if (0x0015..=0x002f).contains(&property) {
                let written = match block {
                    0 => self
                        .device
                        .inputs_mut()
                        .get_mut(channel)
                        .map(|c| reset_defaults::write_input(c, property, number))
                        .unwrap_or(false),
                    2 => {
                        let side = channel % 2;
                        self.device
                            .outputs_mut()
                            .get_mut(channel)
                            .map(|c| reset_defaults::write_output(c, property, number, side))
                            .unwrap_or(false)
                    }
                    _ => false,
                };
                if written {
                    self.sync_dsp(block, channel);
                }
                return written;
            }
            if matches!(property, 0x0030 | 0x0033) {
                let field = if property == 0x0030 {
                    FieldId::HideState
                } else {
                    FieldId::Reserved1
                };
                if let Some(model_id) = self.model_channel_id(block, channel) {
                    self.set_channel_host_number(model_id, field, number);
                }
                return true;
            }
            let hardware = self.sync_scalar_field(id, block, channel, property, on, number);
            if property == 0x000a && block <= 1 {
                let scope = self.device.solo(id).unwrap_or(false)
                    || (self.pfl_mode && self.channel_pfl(id).unwrap_or(false));
                let outputs = self.device.outputs().len();
                for dest in 0..HARDWARE_DESTINATION_BASE + outputs {
                    let cell = self.cell_mut(block, channel, dest);
                    let bits = cell.flags as i64;
                    cell.flags = if scope {
                        (bits | 0x40) as f32
                    } else {
                        (bits & !0x40) as f32
                    };
                }
            }
            let model = match block {
                0 => self
                    .device
                    .inputs_mut()
                    .get_mut(channel)
                    .map(|c| reset_defaults::write_input(c, property, number))
                    .unwrap_or(false),
                1 => self
                    .device
                    .playbacks_mut()
                    .get_mut(channel)
                    .map(|c| reset_defaults::write_playback(c, property, number))
                    .unwrap_or(false),
                2 => {
                    let side = channel % 2;
                    self.device
                        .outputs_mut()
                        .get_mut(channel)
                        .map(|c| reset_defaults::write_output(c, property, number, side))
                        .unwrap_or(false)
                }
                _ => false,
            };
            let handled = model
                || hardware
                || if Self::host_only(block, property).is_some() {
                    self.host_fields.insert(key, number);
                    true
                } else {
                    false
                };
            // Output No Trim is a real device field and the host re-runs the
            // Main-display scan for every source after it changes.  A saved
            // state restores the field without replaying that transition; the
            // saved Main records then win.
            if block == 2 && property == 0x0012 {
                let _ = self.device.submit_now(WriteOp::NoTrim { channel, on });
                if !self.loading && handled {
                    self.recompute_main_display();
                }
            }
            handled
        }
    }

    /// Write the hardware side of a scalar channel field.  The model write
    /// follows, so a device clamp cannot replace the host value.
    fn sync_scalar_field(
        &mut self,
        id: ChannelId,
        block: u8,
        channel: usize,
        property: u16,
        on: bool,
        number: f32,
    ) -> bool {
        match (block, property) {
            (_, 0x0002) => self.device.submit_now(WriteOp::Mute { channel: id, on }).is_ok(),
            (0, 0x0005) => self
                .device
                .submit_now(WriteOp::InputGain {
                    channel,
                    gain: number.max(0.0).round() as u32,
                })
                .is_ok(),
            (0, 0x000d) => self.device.submit_now(WriteOp::InputPhantom { channel, on }).is_ok(),
            (0, 0x0014) => self.device.submit_now(WriteOp::InputPad { channel, on }).is_ok(),
            (0, 0x000e) => self
                .device
                .submit_now(WriteOp::InputInstrument { channel, on })
                .is_ok(),
            (0, 0x0010) => self.device.submit_now(WriteOp::Autoset { channel, on }).is_ok(),
            // The bulk load path restores the saved state through the device
            // model.  Client writes use the model action and never reach here.
            (0, 0x0008) => self.device.submit_now(WriteOp::InputMsProc { channel, on }).is_ok(),
            (1, 0x0008) => self
                .device
                .submit_now(WriteOp::PlaybackMsProc { channel, on })
                .is_ok(),
            (0, 0x0007) => self.device.submit_now(WriteOp::Phase { channel, on }).is_ok(),
            (2, 0x0007) => self.device.submit_now(WriteOp::OutputPhase { channel, on }).is_ok(),
            (0, 0x0004) | (2, 0x0004) => self
                .device
                .submit_now(WriteOp::RefLevel {
                    channel,
                    code: number.round().clamp(0.0, 255.0) as u16,
                })
                .is_ok(),
            (_, 0x0009) => self
                .device
                .submit_now(WriteOp::ChannelWidth {
                    channel: id,
                    width: number.clamp(-1.0, 1.0),
                })
                .is_ok(),
            (0, 0x000a) | (1, 0x000a) => self.device.submit_now(WriteOp::Pfl { channel: id, on }).is_ok(),
            (_, 0x000b) => self
                .device
                .submit_now(WriteOp::ChannelFxSend {
                    channel: id,
                    db: number.clamp(-65.0, 0.0),
                })
                .is_ok(),
            _ => false,
        }
    }

    /// Set one output EQ or dynamics field through the semantic action.
    /// Set one output DSP field through the Output row.
    fn set_output_dsp(
        &mut self,
        index: usize,
        property: u16,
        field_id: FieldId,
        value: f32,
    ) -> WriteOutcome {
        let Some(order) =
            compiled_law_order(TransitionKind::Output, Direction::Any, LawContext::ANY)
        else {
            return WriteOutcome::Rejected;
        };
        let before = self.state.clone();
        let mut outcome = None;
        for law in order {
            if law == LawId::OutputStripLeaf {
                outcome = Some(self.output_strip_leaf_dsp_law(index, property, field_id, value));
            }
        }
        let outcome = outcome.unwrap_or(WriteOutcome::Rejected);
        self.finish_law_transition(TransitionKind::Output, &before);
        outcome
    }

    fn output_strip_leaf_dsp_law(
        &mut self,
        index: usize,
        property: u16,
        field_id: FieldId,
        value: f32,
    ) -> WriteOutcome {
        self.apply_output_dsp(index, property, field_id, value)
    }

    /// The output DSP body. The OutputStripLeaf law selects it.
    fn apply_output_dsp(
        &mut self,
        index: usize,
        property: u16,
        field_id: FieldId,
        value: f32,
    ) -> WriteOutcome {
        let profile = mixer_profile::for_device(self.device.as_device());
        let Some(id) = mixer_projection::output_id(self.device.as_device(), profile, index) else {
            return WriteOutcome::Rejected;
        };
        let linked = self.device.output_linked(index / 2);
        let partner = index ^ 1;
        let partner_id = if linked {
            mixer_projection::output_id(self.device.as_device(), profile, partner)
        } else {
            None
        };
        let side = index % 2;
        let Some(output) = self.device.outputs_mut().get_mut(index) else {
            return WriteOutcome::Rejected;
        };
        if !reset_defaults::write_output(output, property, value, side) {
            return WriteOutcome::Rejected;
        }
        self.sync_dsp(2, index);
        // A linked output pair has one EQ and dynamics block.  The RME link
        // law mirrors every pair-wide strip field; write the same property
        // on the partner and refresh its DSP block.
        let partner_written = if linked {
            self.device
                .outputs_mut()
                .get_mut(partner)
                .is_some_and(|partner_output| {
                    reset_defaults::write_output(
                        partner_output,
                        property,
                        value,
                        partner % 2,
                    )
                })
        } else {
            false
        };
        if partner_written {
            self.sync_dsp(2, partner);
        }
        let actual = self
            .device
            .outputs()
            .get(index)
            .and_then(|output| reset_defaults::read_output(output, property, side))
            .unwrap_or(value);
        let stored = if matches!(
            field_id,
            FieldId::LowCutEnabled
                | FieldId::EqEnabled
                | FieldId::DynamicsEnabled
                | FieldId::AutoLevelEnabled
        ) {
            Value::Bool(actual >= 0.5)
        } else {
            Value::Number(actual)
        };
        self.state.channels.entry(id).or_default().fields.insert(
            field_id,
            FieldValue {
                value: stored.clone(),
                meta: ValueMeta::new(
                    Authority::Device,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
        if partner_written {
            if let Some(partner_id) = partner_id {
                self.state
                    .channels
                    .entry(partner_id)
                    .or_default()
                    .fields
                    .insert(
                        field_id,
                        FieldValue {
                            value: stored,
                            meta: ValueMeta::new(
                                Authority::Device,
                                Sync::InSync,
                                Storage::Primary,
                                Persistence::Snapshot,
                            ),
                        },
                    );
            }
        }
        WriteOutcome::Acked
    }

    /// Push the updated EQ/dynamics struct to the device.  The model write
    /// already happened, so the backend reads the host value.
    fn sync_dsp(&mut self, block: u8, channel: usize) {
        match block {
            0 => {
                let eq = self.device.inputs().get(channel).and_then(|c| c.eq);
                if let Some(eq) = eq {
                    let _ = self.device.submit_now(WriteOp::ApplyInputEq { channel, eq });
                }
                let dynamics = self
                    .device
                    .inputs()
                    .get(channel)
                    .and_then(|c| c.dynamics);
                if let Some(dynamics) = dynamics {
                    let _ = self.device.submit_now(WriteOp::DynamicsBlock {
                        channel: ChannelId::Input(channel),
                        dynamics,
                    });
                }
            }
            2 => {
                let eq = self.device.outputs().get(channel).and_then(|c| c.eq);
                if let Some(eq) = eq {
                    let _ = self.device.submit_now(WriteOp::OutputEq { channel, eq });
                }
                let dynamics = self
                    .device
                    .outputs()
                    .get(channel)
                    .and_then(|c| c.dynamics);
                if let Some(dynamics) = dynamics {
                    let _ = self.device.submit_now(WriteOp::DynamicsBlock {
                        channel: ChannelId::Output(channel),
                        dynamics,
                    });
                }
            }
            _ => {}
        }
    }

    /// Clear every channel EQ and dynamics processor to the reset defaults.
    fn clear_effects(&mut self) {
        self.device.reset_channel_defaults(0x15, 0x2f);
    }

    /// Reset the scalar strip defaults of every family over a field range.
    fn reset_channel_fields(&mut self, start: u16, end: u16) {
        self.device.reset_channel_defaults(start, end);
        self.reset_host_fields(start, end);
        // The field pass is a device write.  A later settings pass re-applies
        // the mute groups from the model's individual mutes, so adopt the
        // reset mutes before that pass.  Otherwise a client mute survives the
        // reset through a stale model value.
        if (start..=end).contains(&0x0002) {
            self.adopt_mutes_from_device();
        }
    }

    /// Adopt every channel's individual mute from the device.
    ///
    /// A reset field pass writes the individual mute to the device.  The mute
    /// group pass that follows reads the model value, so the model must hold
    /// the reset value before the groups are re-applied.
    fn adopt_mutes_from_device(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for (family, count) in [
            (Family::Input, self.device.inputs().len()),
            (Family::Playback, self.device.playbacks().len()),
            (Family::Output, self.device.outputs().len()),
        ] {
            for index in 0..count {
                let id = match family {
                    Family::Input => {
                        mixer_projection::family_id(profile, Family::Input, index)
                    }
                    Family::Playback => {
                        mixer_projection::family_id(profile, Family::Playback, index)
                    }
                    Family::Output => {
                        mixer_projection::output_id(self.device.as_device(), profile, index)
                    }
                };
                let Some(id) = id else {
                    continue;
                };
                let Some(actual) = self.family_bool(family, index, FieldId::Mute) else {
                    continue;
                };
                if let Some(entry) = self
                    .state
                    .channels
                    .get_mut(&id)
                    .and_then(|channel| channel.fields.get_mut(&FieldId::Mute))
                {
                    entry.value = Value::Bool(actual);
                    entry.meta.sync = Sync::InSync;
                }
            }
        }
    }

    /// Clear the solo flag of every matrix cell.
    fn clear_solos(&mut self) {
        let pairs = self.device.output_pair_count();
        for index in 0..self.device.inputs().len() {
            // PFL uses the channel-level solo scope (pair `usize::MAX`), so
            // clearing only the pair scopes leaves the cell flag set.
            let _ = self.device.submit_now(WriteOp::SoloLeaf {
                channel: ChannelId::Input(index),
                on: false,
            });
            for pair in 0..pairs {
                let _ = self.device.submit_now(WriteOp::SoloAt {
                    channel: ChannelId::Input(index),
                    pair,
                    on: false,
                });
            }
        }
        for index in 0..self.device.playbacks().len() {
            let _ = self.device.submit_now(WriteOp::SoloLeaf {
                channel: ChannelId::Playback(index),
                on: false,
            });
            for pair in 0..pairs {
                let _ = self.device.submit_now(WriteOp::SoloAt {
                    channel: ChannelId::Playback(index),
                    pair,
                    on: false,
                });
            }
        }
        for cell in self.cells.values_mut() {
            // Solo lives in bit 6.  The fader group mask lives in bits
            // 12..16 and is not part of the solo clear.
            cell.flags = ((cell.flags.round() as i64 as u32)
                & crate::groups::FADER_GROUP_MASK) as f32;
        }
        // The Main row is not part of the hardware destination reconcile, and
        // a loaded state can carry a solo flag there.  Clear the solo bit
        // with the store so the served Main row follows the reset; keep the
        // fader group mask.
        for cell in self.state.cells.values_mut() {
            let bits = match cell.flags.value {
                Value::Flags(flags) => flags.bits(),
                Value::Number(number) => number.round() as i64 as u32,
                _ => 0,
            };
            cell.flags.value = Value::Flags(CellFlags::from_bits(
                bits & crate::groups::FADER_GROUP_MASK,
            ));
        }
    }

    /// Restore the factory pair links: inputs 1/2 and 3/4 are mono, every
    /// other pair is linked. The derived rebuild runs only on an actual link
    /// change, as in the host; there is no trailing centre pass.
    fn set_factory_links(&mut self) {
        for pair in 0..(self.device.inputs().len() + 1) / 2 {
            let _ = self.device.submit_now(WriteOp::Link {
                family: Family::Input,
                pair,
                linked: pair >= 2,
            });
        }
        for pair in 0..(self.device.playbacks().len() + 1) / 2 {
            let _ = self.device.submit_now(WriteOp::Link {
                family: Family::Playback,
                pair,
                linked: true,
            });
        }
        for pair in 0..(self.device.outputs().len() + 1) / 2 {
            let _ = self.device.submit_now(WriteOp::Link {
                family: Family::Output,
                pair,
                linked: true,
            });
        }
        for (block, source) in self.all_sources() {
            let linked = self.source_linked(block, source);
            self.link_leaves.insert((block, source as u8), linked);
        }
    }

    /// Set every output fader to 0 dB.
    fn set_output_volumes(&mut self) {
        for pair in 0..self.device.output_pair_count() {
            let _ = self.device.submit_now(WriteOp::OutputVolume { pair, side: 0, volume: 1.0 });
            let _ = self.device.submit_now(WriteOp::OutputVolume { pair, side: 1, volume: 1.0 });
        }
        // The output fader pan is the pair balance; the reset default is
        // centre.  The volume setter does not clear it.
        for channel in self.device.outputs_mut() {
            channel.balance = 0;
        }
    }

    /// The monitor pass writes the factory monitor levels. They are
    /// constants, not the current recall setting: value 4000 does not
    /// reset the settings table, and the host still writes them over a
    /// dirtied recall level. Main and Main B take -10 dB on both sides;
    /// each assigned Phones pair takes -20 dB on both sides. Unassigned
    /// paths are skipped (the host guards each write on assignment >= 0).
    fn set_main_out_monitor_level(&mut self) {
        let mut writes: Vec<(usize, f32)> = Vec::new();
        if let Some(main) = self.device.settings().main_out {
            writes.push((main, RESET_MAIN_OUT_DB));
        }
        if let Some(main_b) = self.device.settings().main_b_out {
            writes.push((main_b, RESET_MAIN_B_DB));
        }
        for slot in 1..=4 {
            if let Some(pair) = self.phones_assignment_pair(slot) {
                writes.push((pair, RESET_PHONES_DB));
            }
        }
        for (pair, db) in writes {
            let gain = db_to_linear(db);
            for side in 0..2 {
                let _ = self.device.submit_now(WriteOp::OutputVolume {
                    pair,
                    side,
                    volume: gain,
                });
            }
        }
    }

    /// Drop seeded matrix-cell records that a reset supersedes.
    fn drop_extra_cells(&mut self) {
        self.extra
            .retain(|(key, _)| crate::state_map::cell_source_block(key).is_none());
    }

    /// The four leaves every field pass writes outside its stated range.
    ///
    /// Inputs and playbacks: FX send off, width 1, phase 0, M/S 0.
    /// Outputs: FX return -65, phase 0. The output Room EQ leaf and the
    /// selector-3 output 0x0c leaf are not modelled on the UCX.
    fn reset_channel_extras(&mut self) {
        for channel in self.device.inputs_mut() {
            channel.fx_send_db = -300.0;
            channel.width = 1.0;
            channel.phase = false;
            channel.ms_proc = false;
        }
        for channel in self.device.playbacks_mut() {
            channel.fx_send_db = -300.0;
            channel.width = 1.0;
            channel.phase = false;
            channel.ms_proc = false;
        }
        for channel in self.device.outputs_mut() {
            channel.fx_return_db = -65.0;
            channel.phase_l = false;
            channel.phase_r = false;
        }
    }

    /// Mark every hardware cell as the reset clear leaves it: level `-300`,
    /// pan `0` and flags `0` for every input and playback source.
    fn mark_all_cells_off(&mut self) {
        let sources = self.all_sources();
        let outputs = self.device.outputs().len();
        for (block, source) in sources {
            for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                let groups = (self.cell(block, source, dest).flags.round() as i64 as u32)
                    & crate::groups::FREE_FADER_BIT;
                self.set_cell(block, source, dest, -300.0, 0.0, groups as f32);
            }
        }
    }

    /// Write one routed cell exactly as the reset routing pass stores it:
    /// level `0`, pan `0`, and only the free-group bit of the existing
    /// mask.  Stored-group bits clear on every reset that rewrites the
    /// cells (verified on selectors 1000/2000/3000 and the total resets).
    fn route_cell(&mut self, block: u8, source: usize, dest: usize) {
        let groups = (self.cell(block, source, dest).flags.round() as i64 as u32)
            & crate::groups::FREE_FADER_BIT;
        self.set_cell(block, source, dest, 0.0, 0.0, groups as f32);
    }

    /// The family routing pass resets input and playback width.
    fn reset_width(&mut self) {
        for channel in self.device.inputs_mut() {
            channel.width = 1.0;
        }
        for channel in self.device.playbacks_mut() {
            channel.width = 1.0;
        }
    }

    /// The selector-2 settings pass: reset the block-3 table from the factory
    /// defaults. The host writes indices 1..64; index 0 (Current Preset) and
    /// index 65 stay. The capability-dependent meter pre/post record 0x001e
    /// is preserved when the unit serves it.
    fn reset_block3_settings(&mut self) {
        let defaults = serialize::default_block3(self.device.as_device());
        for (key, value) in defaults {
            let property = key[0] as u16 | (key[1] as u16) << 8;
            if !(1..=0x40).contains(&property) || property == 0x001e {
                continue;
            }
            // Block-3 0x0018 is the cued output channel.  The settings table
            // clears it to -1; the model serves it from the cue field, so the
            // cue itself must be released for the reset postcondition to hold.
            if property == 0x0018 {
                if value_f32(&value) < 0.0 {
                    if let Some(index) = self.device.cue() {
                        let _ = self.set_output_cue(index, false);
                    } else {
                        self.state.monitor.global.fields.insert(
                            FieldId::CueChannel,
                            FieldValue {
                                value: Value::Number(-1.0),
                                meta: ValueMeta::new(
                                    Authority::Host,
                                    Sync::Reported,
                                    Storage::Primary,
                                    Persistence::Device,
                                ),
                            },
                        );
                    }
                }
                continue;
            }
            // The host writes every settings index 1..64 from the descriptor
            // defaults.  The Control Room indices are part of that range:
            // the factory Main Out is profile data, and the remaining
            // monitor assignments have their factory value in the table.
            if !self.write_monitor(property, value_f32(&value)) {
                self.remember_extra(key, value);
            }
        }
        // The reference-group settings follow the field-pass defaults:
        // every channel leaf was just reset to code 1 (the descriptor
        // default for field 0x0004), so the group codes reset to 1 too.
        // Without this the projection keeps serving the pre-reset group
        // code over the reset channel leaves.
        if mixer_profile::for_device(self.device.as_device()).model == "Fireface UC" {
            let _ = self.device.submit_now(WriteOp::LineInRef(1));
        } else {
            let _ = self.device.submit_now(WriteOp::LineInRef58(1));
        }
        let _ = self.device.submit_now(WriteOp::LineOutRef(1));
        let _ = self.device.submit_now(WriteOp::PhonesRef(1));
    }

    /// Output pairs that the link transition leaves alone: the monitor
    /// assignments.
    /// Whether a source has no audible send because its mute is on.
    fn source_muted(&self, channel: ChannelId) -> bool {
        match channel {
            ChannelId::Input(index) => self
                .device
                .inputs()
                .get(index)
                .map(|channel| channel.mute)
                .unwrap_or(false),
            ChannelId::Playback(index) => self
                .device
                .playbacks()
                .get(index)
                .map(|channel| channel.mute)
                .unwrap_or(false),
            ChannelId::Output(_) => false,
        }
    }

    fn is_monitor_output_pair(&self, pair: usize) -> bool {
        let settings = self.device.settings();
        let main = settings
            .main_out
            .or_else(|| self.factory_monitor_output_pair());
        Some(pair) == main
            || Some(pair) == settings.main_b_out
            || (1..=4).any(|slot| self.phones_assignment_pair(slot) == Some(pair))
    }

    /// The monitor output pair in the output display domain.
    ///
    /// Playback records and the block-3 Main/Phones assignments use display
    /// channels.  The reset link transition compares its playback pair index
    /// in that domain.  Main Out and Main B are stored internally, so convert
    /// them back to display pairs first.
    fn is_monitor_output_display_pair(&self, display_pair: usize) -> bool {
        let settings = self.device.settings();
        let order = self.device.output_display_order();
        let main = settings
            .main_out
            .map(|pair| internal_to_display(&order, pair))
            .or_else(|| {
                let display = self.device.factory_main_out_channel();
                (display >= 0.0).then_some(display as usize / 2)
            });
        let main_b = settings
            .main_b_out
            .map(|pair| internal_to_display(&order, pair));
        Some(display_pair) == main
            || Some(display_pair) == main_b
            || (1..=4).any(|slot| {
                self.phones_assignment(slot)
                    .map(|channel| channel / 2)
                    == Some(display_pair)
            })
    }

    /// The factory Main Out pair used when no Main Out assignment is stored.
    /// The unit reports the display channel; the model stores the internal
    /// pair.
    fn factory_monitor_output_pair(&self) -> Option<usize> {
        let display = self.device.factory_main_out_channel();
        if display < 0.0 {
            None
        } else {
            Some(display_to_internal(self.device.as_device(), display as usize) / 2)
        }
    }

    /// The Remote channel value of one Phones assignment. Slot 1 is
    /// `phones_out`; slots 2..4 complete the four Phones channels.
    fn phones_assignment(&self, slot: usize) -> Option<usize> {
        let settings = self.device.settings();
        match slot {
            1 => settings.phones_out,
            2 => settings.phones_2_out,
            3 => settings.phones_3_out,
            4 => settings.phones_4_out,
            _ => None,
        }
    }

    fn phones_assignment_mut(&mut self, slot: usize) -> Option<&mut Option<usize>> {
        let settings = self.device.settings_mut();
        match slot {
            1 => Some(&mut settings.phones_out),
            2 => Some(&mut settings.phones_2_out),
            3 => Some(&mut settings.phones_3_out),
            4 => Some(&mut settings.phones_4_out),
            _ => None,
        }
    }

    /// The internal output pair of one Remote output channel.
    fn assigned_output_pair(&self, channel: Option<usize>) -> Option<usize> {
        let channel = channel?;
        let order = self.device.output_display_order();
        Some(order.get(channel / 2).copied().unwrap_or(channel / 2))
    }

    /// The Phones assignment pair of one slot.
    fn phones_assignment_pair(&self, slot: usize) -> Option<usize> {
        self.assigned_output_pair(self.phones_assignment(slot))
    }

    /// The internal output pair assigned to one monitor path.
    fn monitor_pair_for_path(
        &self,
        path: crate::mixer_model::PathId,
    ) -> Option<usize> {
        use crate::mixer_model::MonitorPath;
        match path.kind {
            MonitorPath::Main => self.device.settings().main_out,
            MonitorPath::MainB => self.device.settings().main_b_out,
            MonitorPath::Phones => self.phones_assignment_pair(path.index as usize + 1),
            MonitorPath::Other => None,
        }
    }

    /// The output pair a Cue/PFL target code selects. Code 0 is the current
    /// Main Out assignment; codes 1..4 are the four Phones assignments.
    fn cue_target_pair_for_code(&self, code: usize) -> Option<usize> {
        match code {
            0 => self.device.settings().main_out,
            1..=4 => self.phones_assignment_pair(code),
            _ => None,
        }
    }

    /// The Cue/PFL target code that selects one output pair, if any.
    fn cue_target_code_for_pair(&self, pair: usize) -> Option<usize> {
        if self.device.settings().main_out == Some(pair) {
            return Some(0);
        }
        (1..=4).find(|&slot| self.phones_assignment_pair(slot) == Some(pair))
    }

    /// The Cue/PFL target code the model carries. A legacy scene stores only
    /// the resolved pair; derive the code from the current assignments then.
    fn cue_target_code(&self) -> Option<usize> {
        let settings = self.device.settings();
        settings
            .cue_target
            .or_else(|| settings.cue_target_pair.and_then(|pair| self.cue_target_code_for_pair(pair)))
    }

    /// Re-resolve the Cue/PFL target pair after the assignment a code names
    /// has moved.
    fn refresh_cue_target(&mut self, code: usize) {
        if self.device.settings().cue_target != Some(code) {
            return;
        }
        let pair = self.cue_target_pair_for_code(code);
        let _ = self.device.submit_now(WriteOp::CueTarget(pair));
    }

    /// Whether a source pair is linked currently.
    fn source_linked(&self, block: u8, source: usize) -> bool {
        match block {
            serialize::BLOCK_SOURCE_INPUT => self.device.input_pair_linked(source / 2),
            serialize::BLOCK_SOURCE_PLAYBACK => self.device.playback_linked(source / 2),
            serialize::BLOCK_SOURCE_OUTPUT => self.device.output_linked(source / 2),
            _ => false,
        }
    }

    /// The M/S leaf of a source channel (strip field 8).
    fn ms_on(&self, block: u8, source: usize) -> bool {
        match block {
            serialize::BLOCK_SOURCE_INPUT => self
                .device
                .inputs()
                .get(source)
                .map(|channel| channel.ms_proc)
                .unwrap_or(false),
            serialize::BLOCK_SOURCE_PLAYBACK => self
                .device
                .playbacks()
                .get(source)
                .map(|channel| channel.ms_proc)
                .unwrap_or(false),
            _ => false,
        }
    }

    /// The two monitor input pairs the join pass skips.  Their block-3 fields
    /// are not decoded; an unset assignment is `-1`, so no pair is skipped on
    /// the captured UCX state.  Open: the field identity (cells law open item).
    fn is_monitor_input_pair(&self, pair: usize) -> bool {
        // Block-3 0x0028/0x0029 are the Talk and Listen source channels
        // (`model+0x14b40` and `model+0x14c08`).  The link transition compares
        // the input pair base, so a source on either channel protects its
        // whole pair.  -1 means unassigned.
        let settings = self.device.settings();
        let talk = settings.talk_channel.map(|channel| channel / 2);
        let listen = settings.listen_channel.map(|channel| channel / 2);
        Some(pair) == talk || Some(pair) == listen
    }

    /// The dB to amplitude helper `FUN_1400067d0`.
    fn cell_amp(level: f32) -> f32 {
        if level >= 6.0 {
            2.0
        } else if level > -65.0 {
            10f32.powf(0.05 * level)
        } else {
            0.0
        }
    }

    fn level_from_amp(amp: f32) -> f32 {
        if amp > 0.0 {
            20.0 * amp.log10()
        } else {
            -300.0
        }
    }

    /// `10*log10(10^(a/10) + 10^(b/10))`, the split-source power sum.
    fn power_sum(a: f32, b: f32) -> f32 {
        let sum = 10f32.powf(a / 10.0) + 10f32.powf(b / 10.0);
        if sum > 0.0 {
            10.0 * sum.log10()
        } else {
            -300.0
        }
    }

    /// The group-2 normalisation: a link write on an output channel rebuilds
    /// every source's cells into that output's destination pair.  A joined
    /// source pair folds to one cell; a split source pair fans out with the
    /// sine pan law when the destination splits.  Only the even output member
    /// rebuilds; the odd member stores its link leaf and nothing else
    /// (verified at 0x14002088c with Reset Mix 4).
    fn normalise_output_pair(&mut self, channel: usize, joined: bool) {
        // No parity gate: an odd-member write reaches the same loops; the
        // destination pair is channel / 2 either way, and the loops read the
        // even destination row.  Verified against the reference for
        // odd-member output splits (2026-12-10).
        // `channel` is an internal output channel; the cell rows are the
        // Remote display rows.  A split on display pair p writes destinations
        // 2 + 2p and 3 + 2p, not the internal pair index.
        let order = self.device.output_display_order();
        let display_pair = internal_to_display(&order, channel / 2);
        let dest = HARDWARE_DESTINATION_BASE + display_pair * 2;
        let reset_balance_pan = self.device.settings().reset_balance_pan;
        if !joined && !self.loading {
            // A group-2 split re-derives Main before it rewrites the cells
            // for a linked source pair.  The new link leaf is already stored,
            // so the scan uses the split projection over the current leaves.
            // Verified in trial 10: the first split left Main at the
            // pre-split maximum while its own cells rose +6.02; the next
            // split then published that earlier cell.  An odd-addressed
            // split leaves the even link leaf stale, so the written pair
            // scans as linked.
            let forced = (channel % 2 == 1).then_some(channel / 2);
            for (block, source) in self.all_sources() {
                if self.source_linked(block, source) {
                    self.recompute_main_source_forced(block, source, forced);
                }
            }
        }
        if joined && !self.loading {
            // A linked source pair derives Main from the pre-fold even cell,
            // then folds.  The joined read projection already hides the odd
            // destination row.  Verified: a linked pair with both rows at
            // 12.04 dB shows Main 12.04 before the fold, then stores 6.02.
            for (block, source) in self.all_sources() {
                if self.source_linked(block, source) {
                    self.recompute_main_source(block, source);
                }
            }
        }
        let sources = self.all_sources();
        for (block, source) in sources {
            let source_linked = self.source_linked(block, source);
            if joined {
                // A linked source pair folds to one cell on the even row and
                // the pair mirror serves the odd member.  A split source pair
                // has two independent mono sends, so both members fold.
                if source_linked && source % 2 == 1 {
                    continue;
                }
                let even = self.cell(block, source, dest);
                let odd = self.cell(block, source, dest + 1);
                if source_linked {
                    // A linked source pair folds as one stereo send: the two
                    // destination rows are averaged and the pair-sum display
                    // offset is removed.
                    let offset = if self.ms_on(block, source) { 0.0 } else { 6.02 };
                    let level = ((even.level + odd.level) * 0.5 - offset)
                        .min(self.cell_level_max(block, source, dest));
                    let pan = if reset_balance_pan {
                        0.0
                    } else {
                        (even.pan + odd.pan) * 0.5
                    };
                    self.set_cell(block, source, dest, level, pan, even.flags);
                } else {
                    // A mono source folds the two destination rows through
                    // the stereo combiner `FUN_140006840`.  Two silent rows
                    // give the -65 dB display default and keep the pan; a
                    // single routed side keeps that side's pan; two routed
                    // sides give the energy sum and the equal-power pan.
                    let amp_even = Self::cell_amp(even.level);
                    let amp_odd = Self::cell_amp(odd.level);
                    let (level, pan) = if amp_even <= 0.0 && amp_odd <= 0.0 {
                        (-65.0, even.pan)
                    } else {
                        (
                            Self::level_from_amp(
                                (amp_even * amp_even + amp_odd * amp_odd).sqrt(),
                            )
                            .min(self.cell_level_max(block, source, dest)),
                            if reset_balance_pan {
                                0.0
                            } else {
                                4.0 / std::f32::consts::PI * amp_odd.atan2(amp_even) - 1.0
                            },
                        )
                    };
                    self.set_cell(block, source, dest, level, pan, even.flags);
                }
            } else {
                // The normaliser reads the even destination row for every
                // source, whether the written channel is even or odd.
                let cell = self.cell(block, source, dest);
                if source_linked {
                    if source % 2 == 1 {
                        // The pair mirror copies the even source's cells.
                        continue;
                    }
                    // A linked source pair at a split destination has the
                    // +6.02 display offset in both cell leaves and hard split
                    // pans.  The Main display reads the device gain, not this
                    // displayed leaf (see main_display).
                    let offset = if self.ms_on(block, source) { 0.0 } else { 6.02 };
                    let level = cell.level + offset;
                    let (pan_even, pan_odd) = if reset_balance_pan {
                        (0.0, 0.0)
                    } else {
                        (-1.0, 1.0)
                    };
                    self.set_cell(block, source, dest, level, pan_even, cell.flags);
                    self.set_cell(block, source, dest + 1, level, pan_odd, cell.flags);
                } else {
                    let amp = Self::cell_amp(cell.level);
                    let pan = cell.pan;
                    let a = (1.0 - pan) * std::f32::consts::FRAC_PI_4;
                    let b = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                    let level_even = Self::level_from_amp(amp * a.sin());
                    let level_odd = Self::level_from_amp(amp * b.sin());
                    self.set_cell(block, source, dest, level_even, cell.pan, cell.flags);
                    let other = self.cell(block, source, dest + 1);
                    self.set_cell(block, source, dest + 1, level_odd, other.pan, other.flags);
                }
            }
        }
        if !self.loading {
            // A split source pair publishes Main after the rewrite.  On a
            // join it folds first, then derives from the folded even cell.
            // On a split it derives from the newly written split cells.
            // Verified: two 0 dB rows with pans 0.4 / 0.6 fold to +3.01 dB;
            // Reset 4 publishes input 15 destination 17 at -7.744 dB.
            let forced = if joined {
                None
            } else {
                (channel % 2 == 1).then_some(channel / 2)
            };
            for (block, source) in self.all_sources() {
                if !self.source_linked(block, source) {
                    self.recompute_main_source_forced(block, source, forced);
                }
            }
        }
        if joined {
            // A join folds into the even row and leaves the odd row stored.
            // The device keeps the cell array; the protocol hides the odd row
            // while the pair is linked (`cell_displayed`).  The stored value
            // becomes visible again when the pair later splits, so erasing it
            // would invent a default.  The hidden marker keeps the repair
            // from folding a joined pair a second time.
            let odd = dest + 1;
            for ((_, _, destination), cell) in self.cells.iter_mut() {
                if *destination as usize == odd {
                    cell.materialised = false;
                }
            }
        }
    }

    /// Fold a linked output pair whose saved cells are still the two split
    /// mono rows.
    ///
    /// The split shape is two materialised destination rows with different
    /// pans.  The join removes the odd row, so a missing odd row is the
    /// folded shape, not a split side.
    fn repair_linked_output_cells(&mut self) {
        let outputs = self.device.outputs().len();
        let order = self.device.output_display_order();
        let sources = self.all_sources();
        let mut repaired = false;
        for pair in 0..(outputs + 1) / 2 {
            if !self.device.output_linked(pair) {
                continue;
            }
            let display_pair = internal_to_display(&order, pair);
            let even_dest = HARDWARE_DESTINATION_BASE + display_pair * 2;
            let odd_dest = even_dest + 1;
            let split_shaped = sources.iter().any(|(block, source)| {
                let even = self.cell(*block, *source, even_dest);
                let odd = self.cell(*block, *source, odd_dest);
                even.materialised
                    && odd.materialised
                    && (even.pan - odd.pan).abs() > 0.01
            });
            if split_shaped {
                self.normalise_output_pair(pair * 2, true);
                repaired = true;
            }
        }
        if repaired {
            self.mirror_linked_source_cells();
            self.recompute_main_display();
        }
    }

    /// The group-0/1 normalisation: a link write on an input or playback
    /// channel rebuilds that source pair's cells across every destination row.
    /// The even source's cell supplies the amplitude and pan for both members;
    /// the split law is the linear clamp, not the sine (verified at
    /// 0x14001ff16 and 0x14001fa2d).
    fn normalise_source_pair(&mut self, block: u8, channel: usize, joined: bool) {
        let base = channel & !1;
        let reset_balance_pan = self.device.settings().reset_balance_pan;
        let outputs = self.device.outputs().len();
        let order = self.device.output_display_order();
        for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
            let offset = dest - HARDWARE_DESTINATION_BASE;
            let display_pair = offset / 2;
            let side = offset % 2;
            let internal = order.get(display_pair).copied().unwrap_or(display_pair);
            let output_linked = self.device.output_linked(internal);
            if side == 1 && output_linked {
                continue;
            }
            let even = self.cell(block, base, dest);
            let odd = self.cell(block, base + 1, dest);
            if joined {
                let amp_even = Self::cell_amp(even.level);
                let amp_odd = Self::cell_amp(odd.level);
                let max = amp_even.max(amp_odd);
                let balance = if reset_balance_pan {
                    0.0
                } else if max > 0.0 {
                    if amp_even <= amp_odd {
                        1.0 - amp_even / amp_odd
                    } else {
                        amp_odd / amp_even - 1.0
                    }
                } else {
                    0.0
                };
                let mut level = Self::level_from_amp(max);
                if !output_linked {
                    level += 6.02;
                }
                // The join writes level and balance leaves only; flags
                // stay per member until the pair mirror copies the
                // written member's cell to its partner.
                self.set_cell(block, base, dest, level, balance, even.flags);
                self.set_cell(block, base + 1, dest, level, balance, odd.flags);
            } else {
                let amp = Self::cell_amp(even.level);
                let pan = even.pan;
                let low = (1.0 - pan).min(1.0);
                let high = (pan + 1.0).min(1.0);
                let (level_even, level_odd, pan_even, pan_odd) = if output_linked {
                    if reset_balance_pan {
                        // ResetBalPan on: the split centres both pans and
                        // leaves the level leaves untouched.  Verified in the
                        // decompiled preference-on branch.
                        let even = self.cell(block, base, dest);
                        let odd = self.cell(block, base + 1, dest);
                        self.set_cell(block, base, dest, even.level, 0.0, even.flags);
                        self.set_cell(
                            block,
                            base + 1,
                            dest,
                            odd.level,
                            0.0,
                            odd.flags,
                        );
                        continue;
                    }
                    // The pair balance is split by the linear clamp: low and
                    // high are (1 - pan) and (1 + pan), so a balance of -0.62
                    // leaves the even side unchanged and attenuates the odd
                    // side by 8.4 dB.  The split then hard-pans both sides.
                    (
                        Self::level_from_amp(amp * low),
                        Self::level_from_amp(amp * high),
                        -1.0,
                        1.0,
                    )
                } else {
                    (
                        Self::level_from_amp(amp * low * 0.5),
                        Self::level_from_amp(amp * high * 0.5),
                        0.0,
                        0.0,
                    )
                };
                self.set_cell(block, base, dest, level_even, pan_even, even.flags);
                self.set_cell(block, base + 1, dest, level_odd, pan_odd, odd.flags);
            }
        }
    }

    /// Write one pair link through the host transition: store the link, run
    /// the cell normalisation for an actual change, then rebuild the Main
    /// display.  A link write that keeps the value does not rebuild.
    fn write_link(&mut self, block: u8, source: usize, joined: bool) {
        // The device is the ground truth for a transition.  The link leaf is
        // the saved host value, not a precondition: a stale leaf must not make
        // a real change look like a no-op or hide a refusal.
        let current = self.source_linked(block, source);
        if current == joined {
            return;
        }
        let pair = source / 2;
        // The monitor output pair is the one row TMFX keeps linked: a split
        // write is acknowledged and the served link stays at 1.  A saved
        // split of a Monitor pair is a refused transition, not a silent
        // success.
        if block == serialize::BLOCK_SOURCE_OUTPUT && !joined && self.is_monitor_output_pair(pair) {
            if self.loading {
                // A Monitor pair is linked by definition.  A saved split is
                // stale state, not a transition to refuse: adopt the linked
                // pair and let the cell repair fold the saved sides.
                log::warn!(
                    "output pair {pair} is a Monitor path; adopting the linked pair"
                );
                let _ = self.device.submit_now(WriteOp::Link {
                family: Family::Output,
                pair,
                linked: true,
            });
                self.link_leaves.insert((block, source as u8), true);
                self.link_leaves.insert((block, (source & !1) as u8), true);
                self.link_leaves.insert((block, (source | 1) as u8), true);
                self.sync_link(Family::Output, source, true);
                return;
            }
            log::warn!(
                "output pair {pair} is a Monitor path; its split is refused"
            );
            return;
        }
        // A Talk or Listen source pair is a Monitor input; TMFX refuses a
        // join.  A saved join must be reported rather than silently dropped.
        if block == serialize::BLOCK_SOURCE_INPUT && joined && self.is_monitor_input_pair(pair) {
            log::warn!(
                "input pair {pair} is a Talk/Listen source; its join is refused"
            );
            if self.loading {
                self.last_load_failure = self.current_key;
            }
            return;
        }
        let before = self.state.clone();
        let kind = if block == serialize::BLOCK_SOURCE_OUTPUT {
            TransitionKind::OutputLink
        } else {
            TransitionKind::SourceLink
        };
        self.run_link_laws(block, source, joined);
        self.finish_law_transition(kind, &before);
    }

    /// Reset both members' width to the 1.0 default (join behaviour).
    fn reset_pair_width(&mut self, family: Family, pair: usize) {
        let left = pair * 2;
        match family {
            Family::Input => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.inputs_mut().get_mut(index) {
                        channel.width = 1.0;
                    }
                }
            }
            Family::Playback => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.playbacks_mut().get_mut(index) {
                        channel.width = 1.0;
                    }
                }
            }
            Family::Output => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.outputs_mut().get_mut(index) {
                        channel.width = 1.0;
                    }
                }
            }
        }
        let profile = mixer_profile::for_device(self.device.as_device());
        for index in [left, left + 1] {
            let Some(id) = mixer_projection::family_id(profile, family, index) else {
                continue;
            };
            if let Some(field) = self
                .state
                .channels
                .get_mut(&id)
                .and_then(|channel| channel.fields.get_mut(&FieldId::Width))
            {
                field.value = Value::Number(1.0);
                field.meta.sync = Sync::InSync;
            }
        }
    }

    /// Restore a written odd member's strip onto both members of a newly
    /// joined pair (see `link_store_law`).
    fn restore_odd_join_strip(&mut self, family: Family, pair: usize, saved: &SavedStrip) {
        let left = pair * 2;
        match (family, saved) {
            (Family::Input, SavedStrip::Input(saved)) => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.inputs_mut().get_mut(index) {
                        channel.mute = saved.mute;
                        channel.solo = saved.solo;
                        channel.phantom = saved.phantom;
                        channel.pad = saved.pad;
                        channel.instrument = saved.instrument;
                        channel.sensitivity = saved.sensitivity;
                        channel.level = saved.level;
                        channel.autoset = saved.autoset;
                        channel.dynamics = saved.dynamics.clone();
                        channel.ref_level = saved.ref_level;
                        channel.eq = saved.eq.clone();
                        channel.pfl = saved.pfl;
                        channel.record = saved.record;
                        channel.trim = saved.trim;
                        channel.width = saved.width;
                        channel.ms_proc = saved.ms_proc;
                        channel.fx_send_db = saved.fx_send_db;
                    }
                }
            }
            (Family::Output, SavedStrip::Output(saved)) => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.outputs_mut().get_mut(index) {
                        channel.mute = saved.mute;
                        channel.solo = saved.solo;
                        channel.record = saved.record;
                        channel.pfl = saved.pfl;
                        channel.phase_l = saved.phase_l;
                        channel.phase_r = saved.phase_r;
                        channel.ms_proc = saved.ms_proc;
                        channel.width = saved.width;
                        channel.gain_value = saved.gain_value;
                        channel.talkback_select = saved.talkback_select;
                        channel.no_trim = saved.no_trim;
                        channel.strip_level = saved.strip_level;
                        channel.eq = saved.eq.clone();
                        channel.dynamics = saved.dynamics.clone();
                        channel.fx_return_db = saved.fx_return_db;
                    }
                }
            }
            (Family::Playback, SavedStrip::Playback(saved)) => {
                for index in [left, left + 1] {
                    if let Some(channel) = self.device.playbacks_mut().get_mut(index) {
                        channel.mute = saved.mute;
                        channel.solo = saved.solo;
                        channel.phase = saved.phase;
                        channel.pfl = saved.pfl;
                        channel.record = saved.record;
                        channel.ms_proc = saved.ms_proc;
                        channel.width = saved.width;
                        channel.trim = saved.trim;
                        channel.fx_send_db = saved.fx_send_db;
                        channel.rev_return_db = saved.rev_return_db;
                        channel.gain_value = saved.gain_value;
                        channel.talkback_select = saved.talkback_select;
                    }
                }
            }
            _ => {}
        }
    }

    /// Copy the written odd member's typed strip fields (except the link
    /// field, which the link sync owns) onto the even partner.
    fn copy_typed_strip_to_partner(&mut self, family: Family, source: usize) {
        let profile = mixer_profile::for_device(self.device.as_device());
        let (Some(odd_id), Some(even_id)) = (
            mixer_projection::family_id(profile, family, source),
            mixer_projection::family_id(profile, family, source & !1),
        ) else {
            return;
        };
        let Some(odd_fields) = self
            .state
            .channels
            .get(&odd_id)
            .map(|channel| channel.fields.clone())
        else {
            return;
        };
        let Some(even) = self.state.channels.get_mut(&even_id) else {
            return;
        };
        for (field_id, value) in odd_fields {
            if field_id != FieldId::Link {
                even.fields.insert(field_id, value);
            }
        }
    }

    /// Store one pair link and reconcile the model leaf from the device.
    /// The normalise law calls this before it rebuilds the cells.
    fn link_store_law(&mut self, block: u8, source: usize, joined: bool) {
        let family = match block {
            serialize::BLOCK_SOURCE_INPUT => Family::Input,
            serialize::BLOCK_SOURCE_PLAYBACK => Family::Playback,
            serialize::BLOCK_SOURCE_OUTPUT => Family::Output,
            _ => return,
        };
        let pair = source / 2;
        // A join copies the written member's strip to the partner.  The
        // device link setters copy even-to-odd unconditionally, which is
        // correct only for an even-addressed write: on an odd-addressed
        // join the reference leaves the odd member's strip standing for
        // the pair.  Save it before the submit so it can be restored onto
        // both members afterwards.  Verified for input mutes (a muted
        // left member becomes unmuted when the join is addressed to the
        // unmuted right member).
        let saved_odd_strip = if joined && source % 2 == 1 {
            match family {
                Family::Input => self
                    .device
                    .inputs()
                    .get(source)
                    .cloned()
                    .map(SavedStrip::Input),
                Family::Playback => self
                    .device
                    .playbacks()
                    .get(source)
                    .cloned()
                    .map(SavedStrip::Playback),
                Family::Output => self
                    .device
                    .outputs()
                    .get(source)
                    .cloned()
                    .map(SavedStrip::Output),
            }
        } else {
            None
        };
        let plan = WritePlan::from_ops(vec![WriteOp::Link {
            family,
            pair,
            linked: joined,
        }]);
        let outcome = self.device.submit(&plan).0;
        if let Some(saved) = saved_odd_strip {
            self.restore_odd_join_strip(family, pair, &saved);
        }
        if joined {
            // The written member's typed strip stands for the pair.
            self.copy_typed_strip_to_partner(family, source);
        }
        if joined {
            // Width is a pair property: a join re-initialises it to 1.0
            // on both members, discarding the split members' widths
            // (verified on the UC for joins addressed either way).
            self.reset_pair_width(family, pair);
        }
        self.link_leaves.insert((block, source as u8), joined);
        if joined {
            // The link transition copies the written member's strip to the
            // partner (`model_setter`).  The even-to-odd pass is the full
            // load and reset normalisation (`FUN_140009d10` with zero).
            self.link_leaves.insert((block, (source & !1) as u8), joined);
            self.link_leaves.insert((block, (source | 1) as u8), joined);
        }
        // The link write is an immediate barrier: the cell normalisation and
        // the Main-display derivation below read the device link state.
        let actual = match family {
            Family::Input => self.device.input_pair_linked(pair),
            Family::Playback => self.device.playback_linked(pair),
            Family::Output => self.device.output_linked(pair),
        };
        let sync = if actual == joined && outcome == WriteOutcome::Acked {
            Sync::InSync
        } else {
            Sync::Divergent
        };
        self.sync_link_with(family, source, actual, sync);
    }

    /// Run the link row through the compiled law application point.
    ///
    /// Only the even member rebuilds the cells; the odd member stores its
    /// link leaf and nothing else (verified at 0x14002088c and 0x14001ff16).
    fn run_link_laws(&mut self, block: u8, source: usize, joined: bool) {
        let kind = if block == serialize::BLOCK_SOURCE_OUTPUT {
            TransitionKind::OutputLink
        } else {
            TransitionKind::SourceLink
        };
        let Some(order) =
            compiled_law_order(kind, Direction::Any, LawContext::ANY)
        else {
            return;
        };
        for law in order {
            self.apply_link_law(law, block, source, joined);
        }
    }

    /// Apply one link law from the compiled row.
    fn apply_link_law(&mut self, law: LawId, block: u8, source: usize, joined: bool) {
        match law {
            LawId::SourceLinkNormalise => {
                self.link_store_law(block, source, joined);
                // No parity gate: an odd-member write runs the same
                // pair normalisation (the loops key on the even base).
                // Verified against the reference for odd-member splits
                // and joins (2026-12-10).
                if !self.loading {
                    self.normalise_source_pair(block, source, joined);
                }
            }
            LawId::OutputLinkNormalise => {
                // MonitorLinkRefusal: a monitor output pair stays
                // linked. A split write is acknowledged and the
                // served link stays at 1; state does not change.
                if !joined
                    && !self.loading
                    && block == serialize::BLOCK_SOURCE_OUTPUT
                    && self.is_monitor_output_pair(source / 2)
                {
                    log::warn!(
                        "output pair {} is a Monitor path; its split is refused",
                        source / 2
                    );
                    return;
                }
                self.link_store_law(block, source, joined);
                if !self.loading {
                    self.normalise_output_pair(source, joined);
                }
            }
            LawId::MirrorLinkedSource => {
                if !self.loading {
                    // A join copies the written member's cells to its
                    // partner.  For an odd-addressed join that direction
                    // is odd-to-even; the global even-to-odd mirror below
                    // then re-copies the same values harmlessly.
                    if joined && source % 2 == 1 && block != serialize::BLOCK_SOURCE_OUTPUT {
                        self.mirror_pair_cells(block, source, source & !1);
                    }
                    self.mirror_linked_source_cells();
                }
            }
            LawId::MainScan => {
                if self.loading {
                    return;
                }
                if block == serialize::BLOCK_SOURCE_OUTPUT {
                    // `normalise_output_pair` re-derives the Main row at the
                    // correct point for both directions: before the cell
                    // rewrite on a split, and per source-pair link state on a
                    // join.  Do not recompute again here.
                } else {
                    // An input or playback link transition recomputes the
                    // written pair only.
                    self.recompute_main_pair_link(block, source, joined);
                }
            }
            LawId::CellReconcile => {
                if !self.loading {
                    self.reconcile_cells();
                }
            }
            other => {
                log::warn!("link row contains an unsupported law: {other:?}");
            }
        }
    }


    /// Selector 4: every channel split. Output monitor pairs are left
    /// unchanged. Playback pair indices are not output monitor pairs.
    fn set_links_mono(&mut self) {
        for channel in 0..self.device.inputs().len() {
            self.write_link(serialize::BLOCK_SOURCE_INPUT, channel, false);
        }
        for channel in 0..self.device.playbacks().len() {
            // Playback records are addressed in display order.  The monitor
            // assignments hold the output display channel; compare in that
            // domain, not against the internal output pair.
            if self.is_monitor_output_display_pair(channel / 2) {
                continue;
            }
            self.write_link(serialize::BLOCK_SOURCE_PLAYBACK, channel, false);
        }
        for channel in 0..self.device.outputs().len() {
            if self.is_monitor_output_pair(channel / 2) {
                continue;
            }
            self.write_link(serialize::BLOCK_SOURCE_OUTPUT, channel, false);
        }
    }

    /// Selector 5: every pair joined. The host links every output pair
    /// before it touches the input and playback pairs, so the derived pans
    /// see the final output topology. It also skips two monitor input pairs;
    /// their block-3 fields are not decoded yet, so every input pair is
    /// linked here.
    fn set_links_stereo(&mut self) {
        for pair in 0..(self.device.outputs().len() + 1) / 2 {
            self.write_link(serialize::BLOCK_SOURCE_OUTPUT, pair * 2, true);
        }
        for pair in 0..(self.device.inputs().len() + 1) / 2 {
            if self.is_monitor_input_pair(pair) {
                continue;
            }
            self.write_link(serialize::BLOCK_SOURCE_INPUT, pair * 2, true);
        }
        for pair in 0..(self.device.playbacks().len() + 1) / 2 {
            self.write_link(serialize::BLOCK_SOURCE_PLAYBACK, pair * 2, true);
        }
    }

    /// Selector 6: inputs split, playbacks and outputs joined. The host
    /// links every output pair before the input and playback transitions.
    fn set_links_admon(&mut self) {
        for pair in 0..(self.device.outputs().len() + 1) / 2 {
            self.write_link(serialize::BLOCK_SOURCE_OUTPUT, pair * 2, true);
        }
        for channel in 0..self.device.inputs().len() {
            self.write_link(serialize::BLOCK_SOURCE_INPUT, channel, false);
        }
        for pair in 0..(self.device.playbacks().len() + 1) / 2 {
            self.write_link(serialize::BLOCK_SOURCE_PLAYBACK, pair * 2, true);
        }
    }

    /// Run one Reset Mix command through the semantic action table.
    ///
    /// The action runs its ordered steps once.  The postcondition is read from
    /// the device.  A failed postcondition is logged with the failing scope
    /// and the command is not retried.
    fn run_reset(&mut self, command: f32) -> bool {
        let command = command.round() as i64;
        let Some(action) = crate::reset_action::get(command) else {
            return false;
        };
        // Reset is a scripted transition: the action table owns the step
        // order and the compiled row owns the declared laws and the
        // postcondition.  A row without the validation law fails closed.
        let Some(order) =
            compiled_law_order(TransitionKind::Reset, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        if !order.contains(&LawId::ResetPostcondition) {
            log::warn!("Reset row has no ResetPostcondition law");
            return false;
        }
        let before = self.state.clone();
        for step in action.steps {
            self.apply_reset_step(*step);
        }
        let outcome = self.verify_reset(action);
        self.last_action_outcome = outcome;
        if outcome != WriteOutcome::Acked {
            log::error!(
                "reset {command} postcondition failed: {outcome:?}: {}",
                self.reset_postcondition_detail(action)
            );
        }
        // A total reset clears the four stored groups of each kind, with
        // or without the settings table (5002 and 5003 alike).  The
        // shift-click quick group is not a stored group and stays.
        if matches!(command, 5002 | 5003)
            || action
                .steps
                .iter()
                .any(|step| matches!(step, crate::reset_action::ResetStep::ResetSettings))
        {
            if action
                .steps
                .iter()
                .any(|step| matches!(step, crate::reset_action::ResetStep::ResetSettings))
            {
                self.groups.clear_stored();
            } else {
                self.groups.clear_stored_members();
            }
            // The Groups card owns the stored groups; the global fader
            // group survives Total Reset.  Clear the stored bits 12..15 and
            // restore bit 16 for every global member.
            self.reset_fader_masks();
        }
        self.finish_law_transition(TransitionKind::Reset, &before);
        true
    }

    /// The declared postcondition of a reset that did not hold.
    fn reset_postcondition_detail(
        &self,
        action: &crate::reset_action::ResetAction,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(mode) = action.expect_links {
            if !self.links_match(mode) {
                parts.push(format!("links expected {mode:?}, observed mismatch"));
            }
        }
        if let Some(mode) = action.expect_routing {
            if !self.routing_matches(mode) {
                parts.push(format!("routing expected {mode:?}, observed mismatch"));
            }
        }
        if let Some(mode) = action.expect_monitor {
            if !self.monitor_matches(mode) {
                parts.push(format!("monitor expected {mode:?}, observed mismatch"));
            }
        }
        if action.expect_solos_clear && !self.solos_clear() {
            parts.push("solo flags not clear".to_string());
        }
        if parts.is_empty() {
            "no declared check reports a mismatch".to_string()
        } else {
            parts.join("; ")
        }
    }

    /// Execute one semantic reset step.
    fn apply_reset_step(&mut self, step: crate::reset_action::ResetStep) {
        use crate::reset_action::ResetStep;
        match step {
            ResetStep::ApplyDefaults { start, end } => {
                self.reset_channel_fields(start, end);
                self.reset_channel_extras();
            }
            ResetStep::ResetSettings => self.reset_block3_settings(),
            ResetStep::SetLinks(mode) => match mode {
                crate::reset_ops::LinkMode::Keep => {}
                crate::reset_ops::LinkMode::Mono => self.set_links_mono(),
                crate::reset_ops::LinkMode::Stereo => self.set_links_stereo(),
                crate::reset_ops::LinkMode::Admon => self.set_links_admon(),
                crate::reset_ops::LinkMode::FromFieldPass => self.set_factory_links(),
            },
            ResetStep::Routing(mode) => {
                if !matches!(mode, crate::reset_ops::RoutingMode::Keep) {
                    self.drop_extra_cells();
                    let _ = self.device.submit_now(WriteOp::ClearAllRoutings);
                    self.mark_all_cells_off();
                    self.reset_width();
                }
                match mode {
                    crate::reset_ops::RoutingMode::Keep => {}
                    crate::reset_ops::RoutingMode::ClearCells => {}
                    crate::reset_ops::RoutingMode::StraightPlayback => {
                        self.straight_playback(false)
                    }
                    crate::reset_ops::RoutingMode::StraightPlaybackToMain => {
                        self.straight_playback(true)
                    }
                }
            }
            ResetStep::Monitor(mode) => match mode {
                crate::reset_ops::MonitorMode::Keep => {}
                crate::reset_ops::MonitorMode::SetOutputVolumes => {
                    self.set_output_volumes();
                    self.set_main_out_monitor_level();
                }
                crate::reset_ops::MonitorMode::ClearAndZero => self.set_output_volumes(),
            },
            ResetStep::RecomputeMain => self.recompute_main_display(),
            ResetStep::ClearSolos => self.clear_solos(),
            ResetStep::ApplyMain => self.apply_main_to_device(),
            ResetStep::Reconcile => {
                self.reconcile_input_bools();
                self.reconcile_input_numbers(true);
                self.reconcile_playback_bools();
                self.reconcile_playback_numbers(true);
                self.reconcile_output_bools();
                self.reconcile_output_numbers(true);
                self.reconcile_cells();
                self.reconcile_links();
            }
        }
    }

    /// Confirm one reset action's postcondition from the device.
    fn verify_reset(&self, action: &crate::reset_action::ResetAction) -> WriteOutcome {
        if let Some(mode) = action.expect_links {
            if !self.links_match(mode) {
                return WriteOutcome::Rejected;
            }
        }
        if let Some(mode) = action.expect_routing {
            if !self.routing_matches(mode) {
                return WriteOutcome::Rejected;
            }
        }
        if let Some(mode) = action.expect_monitor {
            if !self.monitor_matches(mode) {
                return WriteOutcome::Rejected;
            }
        }
        if action.expect_solos_clear && !self.solos_clear() {
            return WriteOutcome::Rejected;
        }
        WriteOutcome::Acked
    }

    /// Whether the device link state matches a reset link mode.
    fn links_match(&self, mode: crate::reset_ops::LinkMode) -> bool {
        use crate::reset_ops::LinkMode;
        let inputs = (self.device.inputs().len() + 1) / 2;
        let playbacks = (self.device.playbacks().len() + 1) / 2;
        let outputs = (self.device.outputs().len() + 1) / 2;
        match mode {
            LinkMode::Keep => true,
            LinkMode::Mono => {
                for pair in 0..inputs {
                    if self.device.input_pair_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..playbacks {
                    if self.is_monitor_output_display_pair(pair) {
                        continue;
                    }
                    if self.device.playback_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..outputs {
                    if self.is_monitor_output_pair(pair) {
                        continue;
                    }
                    if self.device.output_linked(pair) {
                        return false;
                    }
                }
                true
            }
            LinkMode::Stereo => {
                for pair in 0..outputs {
                    if !self.device.output_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..inputs {
                    if self.is_monitor_input_pair(pair) {
                        continue;
                    }
                    if !self.device.input_pair_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..playbacks {
                    if !self.device.playback_linked(pair) {
                        return false;
                    }
                }
                true
            }
            LinkMode::Admon => {
                for pair in 0..outputs {
                    if !self.device.output_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..inputs {
                    if self.device.input_pair_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..playbacks {
                    if !self.device.playback_linked(pair) {
                        return false;
                    }
                }
                true
            }
            LinkMode::FromFieldPass => {
                for pair in 0..inputs {
                    let expected = pair >= 2;
                    if self.device.input_pair_linked(pair) != expected {
                        return false;
                    }
                }
                for pair in 0..playbacks {
                    if !self.device.playback_linked(pair) {
                        return false;
                    }
                }
                for pair in 0..outputs {
                    if !self.device.output_linked(pair) {
                        return false;
                    }
                }
                true
            }
        }
    }

    /// Whether the device routing matches a reset routing mode.
    fn routing_matches(&self, mode: crate::reset_ops::RoutingMode) -> bool {
        use crate::reset_ops::RoutingMode;
        match mode {
            RoutingMode::Keep => true,
            RoutingMode::ClearCells => {
                for index in 0..self.device.inputs().len() {
                    if !self
                        .device
                        .routed_pairs_for(ChannelId::Input(index))
                        .is_empty()
                    {
                        return false;
                    }
                }
                for index in 0..self.device.playbacks().len() {
                    if !self
                        .device
                        .routed_pairs_for(ChannelId::Playback(index))
                        .is_empty()
                    {
                        return false;
                    }
                }
                true
            }
            RoutingMode::StraightPlayback | RoutingMode::StraightPlaybackToMain => {
                for index in 0..self.device.playbacks().len() {
                    if self.device.playback_linked(index / 2) && index % 2 == 1 {
                        continue;
                    }
                    let pair = self
                        .device
                        .output_display_order()
                        .get(index / 2)
                        .copied()
                        .unwrap_or(index / 2);
                    if !self
                        .device
                        .matrix_cell_routed(ChannelId::Playback(index), pair)
                    {
                        return false;
                    }
                }
                if matches!(mode, RoutingMode::StraightPlaybackToMain) {
                    if let Some(main) = self.device.settings().main_out {
                        for index in 0..self.device.playbacks().len() {
                            if self.device.playback_linked(index / 2) && index % 2 == 1 {
                                continue;
                            }
                            if !self
                                .device
                                .matrix_cell_routed(ChannelId::Playback(index), main)
                            {
                                return false;
                            }
                        }
                    }
                }
                true
            }
        }
    }

    /// Whether the output faders match a reset monitor mode.
    fn monitor_matches(&self, mode: crate::reset_ops::MonitorMode) -> bool {
        use crate::reset_ops::MonitorMode;
        match mode {
            MonitorMode::Keep => true,
            MonitorMode::SetOutputVolumes | MonitorMode::ClearAndZero => {
                let main = if matches!(mode, MonitorMode::SetOutputVolumes) {
                    self.device.settings().main_out
                } else {
                    None
                };
                // Selector 3 (ClearAndZero) writes no monitor levels;
                // the level expectations apply only to SetOutputVolumes.
                let set_volumes = matches!(mode, MonitorMode::SetOutputVolumes);
                let main_b = if set_volumes {
                    self.device.settings().main_b_out
                } else {
                    None
                };
                for pair in 0..self.device.output_pair_count() {
                    let phones = set_volumes
                        && (1..=4).any(|slot| {
                            self.phones_assignment_pair(slot) == Some(pair)
                        });
                    let expected = if Some(pair) == main {
                        db_to_linear(RESET_MAIN_OUT_DB)
                    } else if Some(pair) == main_b {
                        db_to_linear(RESET_MAIN_B_DB)
                    } else if phones {
                        db_to_linear(RESET_PHONES_DB)
                    } else {
                        1.0
                    };
                    for side in 0..2 {
                        let actual = self.device.outputs()[pair * 2 + side].volume;
                        if (actual - expected).abs() > 0.01 {
                            return false;
                        }
                    }
                }
                true
            }
        }
    }

    /// Whether every matrix cell solo flag is clear.
    fn solos_clear(&self) -> bool {
        self.cells.values().all(|cell| cell.flags == 0.0)
    }

    /// Route every playback channel to the output of the same index, and
    /// optionally mix every playback down to Main Out.
    fn straight_playback(&mut self, all_to_main: bool) {
        let _ = self.device.submit_now(WriteOp::ClearAllRoutings);
        let outputs = self.device.outputs().len();
        let order = self.device.output_display_order();
        for index in 0..self.device.playbacks().len().min(outputs) {
            // A linked playback pair routes once from its even base.  A split
            // pair routes each mono channel to its own destination side.
            if self.device.playback_linked(index / 2) && index % 2 == 1 {
                continue;
            }
            // Straight playback maps playback i to display output i.
            let display_pair = index / 2;
            let pair = order.get(display_pair).copied().unwrap_or(display_pair);
            let dest_base = 2 + display_pair * 2;
            if self.device.output_linked(pair) {
                // A linked output pair has one pair-level send.
                let _ = self.device.submit_now(WriteOp::PairVolume {
                    channel: ChannelId::Playback(index),
                    pair,
                    gain: 1.0,
                });
                self.route_cell(1, index, dest_base);
            } else if self.device.playback_linked(index / 2) {
                // The reset routing writes both mono cells of a linked source
                // pair, not only the source's own side.
                let blocks = self.device.matrix_blocks_for_pair(pair);
                for (side, &block) in blocks.iter().enumerate() {
                    let _ = self.device.submit_now(WriteOp::MatrixCell {
                        channel: ChannelId::Playback(index),
                        block,
                        gain: 1.0,
                    });
                    self.route_cell(1, index, dest_base + side);
                }
            } else {
                let block = self.device.matrix_blocks_for_pair(pair)[index % 2];
                let _ = self.device.submit_now(WriteOp::MatrixCell {
                    channel: ChannelId::Playback(index),
                    block,
                    gain: 1.0,
                });
                self.route_cell(1, index, dest_base + index % 2);
            }
        }
        if all_to_main {
            // The Main Out pair is one destination.  A linked pair takes one
            // pair-level send; a split pair takes one cell per block.
            let main = self.device.settings().main_out.unwrap_or(0);
            let blocks = self.device.matrix_blocks_for_pair(main);
            let linked = self.device.output_linked(main);
            let main_dest = 2 + internal_to_display(&order, main) * 2;
            for index in 0..self.device.playbacks().len() {
                if self.device.playback_linked(index / 2) && index % 2 == 1 {
                    continue;
                }
                let channel = ChannelId::Playback(index);
                if linked {
                    let _ = self.device.submit_now(WriteOp::PairVolume {
                        channel,
                        pair: main,
                        gain: 1.0,
                    });
                    self.route_cell(1, index, main_dest);
                } else if self.device.playback_linked(index / 2) {
                    for (side, &block) in blocks.iter().enumerate() {
                        let _ = self.device.submit_now(WriteOp::MatrixCell {
                            channel,
                            block,
                            gain: 1.0,
                        });
                        self.route_cell(1, index, main_dest + side);
                    }
                } else {
                    for &block in &blocks {
                        let _ = self.device.submit_now(WriteOp::MatrixCell {
                            channel,
                            block,
                            gain: 1.0,
                        });
                    }
                    self.route_cell(1, index, main_dest);
                    self.route_cell(1, index, main_dest + 1);
                }
            }
        }
    }

    /// The source channel for one side of a split destination.  A linked
    /// source pair uses its even channel on the left and its odd channel on
    /// the right; a split source pair already addresses one channel.
    fn source_for_destination_side(channel: ChannelId, side: usize) -> ChannelId {
        match channel {
            ChannelId::Input(index) => ChannelId::Input((index & !1) | side),
            ChannelId::Playback(index) => ChannelId::Playback((index & !1) | side),
            ChannelId::Output(_) => channel,
        }
    }

    /// The channel id of a source index in the mixer.  `source_block` is 0
    /// for hardware inputs and 1 for software playback.
    fn source(&self, source_block: u8, index: usize) -> Option<ChannelId> {
        match source_block {
            0 if index < self.device.inputs().len() => Some(ChannelId::Input(index)),
            1 if index < self.device.playbacks().len() => Some(ChannelId::Playback(index)),
            _ => None,
        }
    }

    /// Apply a Control Room (block 3) key.  The keys and their device calls
    /// are the spec's section 4.8 table.  Keys the device trait cannot drive
    /// (phones assignment, global mute/solo, talkback) are reported as
    /// unsupported rather than silently accepted.
    /// The Control Room values the UCX Talkback generator consumes.
    fn talkback_config(&self) -> TalkbackConfig {
        talkback_config_from_settings(self.device.settings())
    }

    /// Apply one block-3 record.
    ///
    /// A monitor assignment or cue target runs the Monitor row.  A group flag
    /// runs the Group row.  A Reverb/Echo property runs the effect setter.
    /// Every other block-3 global is a Set on a monitor field; the Set derived
    /// law applies the device side effect and reprojects the monitor state.
    fn write_monitor(&mut self, property: u16, value: f32) -> bool {
        let on = value >= 0.5;
        if (0x2c..=0x40).contains(&property) {
            // The effect block is model data: a unit without FX has no
            // Reverb or Echo struct and refuses the property.
            let supported = if property <= 0x39 {
                self.device.settings().reverb.is_some()
            } else {
                self.device.settings().echo.is_some()
            };
            if !supported {
                return false;
            }
            let handled = self.write_monitor_inner(property, value);
            if handled {
                if let Some(field) = crate::serialize::monitor_field(property) {
                    self.store_monitor_field(field, value);
                }
            }
            return handled;
        }
        if let Some((kind, group)) = crate::groups::GroupKind::from_flag_property(property) {
            return self.set_group_flag(kind, group, on);
        }
        if property == 0x000f {
            return self.set_global_fader_enabled(on);
        }
        if (0x0011..=0x0016).contains(&property) || property == 0x0019 {
            return self.write_monitor_row(property, value);
        }
        self.write_monitor_global(property, value)
    }

    /// Apply one monitor assignment or cue target through the Monitor row.
    ///
    /// Each row law has its own body: the assignment writes the selected
    /// monitor pair, the link law establishes the pair link and Main send,
    /// and the cue law moves the cue target.  Protection and refusal validate
    /// the postconditions.
    fn write_monitor_row(&mut self, property: u16, value: f32) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Monitor, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        let before = self.state.clone();
        let assignment = (0x0011..=0x0016).contains(&property);
        let mut handled = false;
        for law in order {
            match law {
                LawId::MonitorAssignment => {
                    if assignment {
                        handled = self.monitor_assignment_law(property, value);
                        if !handled {
                            break;
                        }
                    }
                }
                LawId::MonitorLink => {
                    if assignment {
                        let ok = self.monitor_link_law(property, value);
                        handled &= ok;
                        if !ok {
                            break;
                        }
                    }
                }
                LawId::MonitorCueTarget => {
                    let ok = self.monitor_cue_law(property, value);
                    if assignment {
                        handled &= ok;
                    } else {
                        handled = ok;
                    }
                    if !ok {
                        break;
                    }
                }
                LawId::MonitorProtection => {
                    if assignment {
                        let ok = self.monitor_protection_law(property, value);
                        handled &= ok;
                        if !ok {
                            break;
                        }
                    }
                }
                LawId::MonitorLinkRefusal => {
                    let _ = self.monitor_link_refusal_law(property, value);
                }
                other => log::warn!("Monitor row contains an unsupported law: {other:?}"),
            }
        }
        if handled {
            self.sync_monitor_state();
        }
        self.finish_law_transition(TransitionKind::Monitor, &before);
        handled
    }

    /// `MonitorAssignment`: write the selected monitor pair or store the
    /// Phones assignment.  The link and cue work belongs to the later laws.
    fn monitor_assignment_law(&mut self, property: u16, value: f32) -> bool {
        match property {
            0x0011 => {
                // Main Out is always assigned.  A request to clear it leaves
                // the current assignment in place.
                if value < 0.0 {
                    return true;
                }
                let pair = monitor_pair(self.device.as_device(), value);
                self.device.submit_now(WriteOp::MainOut(pair)).is_ok()
            }
            0x0012 => {
                let pair = monitor_pair(self.device.as_device(), value);
                self.device.submit_now(WriteOp::MainOutB(pair)).is_ok()
            }
            0x0013..=0x0016 => {
                let slot = (property - 0x0013 + 1) as usize;
                if let Some(assignment) = self.phones_assignment_mut(slot) {
                    // A monitor path is a stereo pair.  Store the pair's base
                    // display channel, as the host does for Main Out.
                    *assignment = (value >= 0.0).then_some(value as usize & !1);
                }
                true
            }
            _ => false,
        }
    }

    /// `MonitorLink`: keep the assigned monitor pair linked and send the Main
    /// bus after a Main Out move.
    fn monitor_link_law(&mut self, property: u16, _value: f32) -> bool {
        match property {
            0x0011 => {
                if let Some(pair) = self.device.settings().main_out {
                    self.confirm_monitor_link(Some(pair));
                    self.apply_main_to_device();
                }
                true
            }
            0x0012 => {
                if let Some(pair) = self.device.settings().main_b_out {
                    self.confirm_monitor_link(Some(pair));
                }
                true
            }
            0x0013..=0x0016 => {
                let slot = (property - 0x0013 + 1) as usize;
                if let Some(pair) = self.phones_assignment_pair(slot) {
                    // A Control Room monitor path is stereo; assigning a
                    // mono pair relinks it, as Main Out does.
                    let _ = self.device.submit_now(WriteOp::Link {
                        family: Family::Output,
                        pair,
                        linked: true,
                    });
                    self.confirm_monitor_link(Some(pair));
                }
                true
            }
            _ => false,
        }
    }

    /// `MonitorCueTarget`: move the Cue/PFL target after an assignment, or
    /// apply the Cue/PFL target switch.
    fn monitor_cue_law(&mut self, property: u16, value: f32) -> bool {
        match property {
            0x0011 => {
                // Target code 0 follows the Main Out assignment.
                self.refresh_cue_target(0);
                true
            }
            0x0013..=0x0016 => {
                let slot = (property - 0x0013 + 1) as usize;
                self.refresh_cue_target(slot);
                true
            }
            0x0019 => {
                // CueToChannel is a switch 0..4: 0 selects the Main Out
                // assignment, 1..4 select the four Phones assignments.  The
                // record is not an output channel number.
                let code = value.round();
                if !(0.0..=4.0).contains(&code) {
                    return false;
                }
                let code = code as usize;
                self.device.settings_mut().cue_target = Some(code);
                let pair = self.cue_target_pair_for_code(code);
                self.device.submit_now(WriteOp::CueTarget(pair)).is_ok()
            }
            _ => false,
        }
    }

    /// `MonitorProtection`: an assigned monitor output pair stays linked.
    fn monitor_protection_law(&self, property: u16, _value: f32) -> bool {
        let pair = match property {
            0x0011 => self.device.settings().main_out,
            0x0012 => self.device.settings().main_b_out,
            0x0013..=0x0016 => {
                let slot = (property - 0x0013 + 1) as usize;
                self.phones_assignment_pair(slot)
            }
            _ => None,
        };
        pair.map_or(true, |pair| self.device.output_linked(pair))
    }

    /// `MonitorLinkRefusal`: a Talk or Listen input join is refused.  Those
    /// records are Set-row monitor globals, not Monitor-row assignments, so
    /// the row itself has nothing to refuse.
    fn monitor_link_refusal_law(&self, _property: u16, _value: f32) -> bool {
        true
    }

    /// Apply one block-3 global monitor field through the Set row.
    fn write_monitor_global(&mut self, property: u16, value: f32) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Set, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        let before = self.state.clone();
        let old_talk = if property == 0x0028 {
            self.device.settings().talk_channel
        } else {
            None
        };
        let old_listen = if property == 0x0029 {
            self.device.settings().listen_channel
        } else {
            None
        };
        let mut handled = false;
        let mut stored = false;
        for law in order {
            match law {
                LawId::SetFieldStore => {
                    stored = self.monitor_global_store(property, value);
                }
                LawId::SetDerivedReconcile => {
                    handled = self.write_monitor_inner(property, value);
                    if handled {
                        // A Talk or Listen source selection relinks the
                        // selected input pair.  The pair is a Monitor input,
                        // so it stays linked while it is selected.
                        if matches!(property, 0x0028 | 0x0029) && value >= 0.0 {
                            let pair = value as usize / 2;
                            if self.device
                                .submit_now(WriteOp::Link {
                                    family: Family::Input,
                                    pair,
                                    linked: true,
                                })
                                .is_ok()
                            {
                                self.sync_link(Family::Input, pair * 2, true);
                                self.link_leaves.insert(
                                    (serialize::BLOCK_SOURCE_INPUT, (pair * 2) as u8),
                                    true,
                                );
                                self.link_leaves.insert(
                                    (serialize::BLOCK_SOURCE_INPUT, (pair * 2 + 1) as u8),
                                    true,
                                );
                            }
                        }
                        // A source change while Talkback is active must
                        // re-apply the talkback routing with the new source.
                        if matches!(property, 0x0028 | 0x0029)
                            && self.device.talkback_active() == Some(true)
                        {
                            let config = self.talkback_config();
                            let _ = self.device
                                .submit_now(WriteOp::Talkback { on: false, config });
                            let _ = self.device
                                .submit_now(WriteOp::Talkback { on: true, config });
                        }
                        if property == 0x0028 {
                            let new = (value >= 0.0).then_some(value as usize);
                            if old_talk != new {
                                self.monitor_talk_source_cells(old_talk, new);
                            }
                        }
                        if property == 0x0029 {
                            let new = (value >= 0.0).then_some(value as usize);
                            if old_listen != new {
                                self.monitor_listen_source_cells(old_listen, new);
                            }
                        }
                        self.sync_monitor_state();
                        if property == 0x0027 {
                            if let Some(field) = serialize::monitor_field(property) {
                                self.store_monitor_field(field, value);
                            }
                        }
                    }
                }
                LawId::SetLinkedMirror
                | LawId::SetPostcondition
                | LawId::SoloPflExclusive => {}
                other => log::warn!("Set row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Set, &before);
        handled || stored
    }

    /// Store one block-3 global field in the monitor state before its device
    /// side effect runs.  The momentary Talkback on/off leaf is stored only
    /// after the device accepts the switch.
    fn monitor_global_store(&mut self, property: u16, value: f32) -> bool {
        let Some(field) = serialize::monitor_field(property) else {
            return false;
        };
        if field == FieldId::TalkbackEnabled {
            return false;
        }
        // An External Input enable with no source assigned is forced to
        // 0.0 in the reference setter (the 0x25 leaf guard).
        let value = if property == 0x0024 && self.ext_in.1.is_none() {
            0.0
        } else {
            value
        };
        self.store_monitor_field(field, value);
        true
    }

    fn store_monitor_field(&mut self, field: FieldId, value: f32) {
        let value = if matches!(
            field,
            FieldId::DimEnabled
                | FieldId::ExternalInputEnabled
                | FieldId::SpeakerBLink
                | FieldId::SpeakerB
                | FieldId::MuteFx
                | FieldId::Mono
                | FieldId::PflMode
                | FieldId::PflExclusive
                | FieldId::TalkbackEnabled
        ) {
            Value::Bool(value >= 0.5)
        } else {
            Value::Number(value)
        };
        self.state.monitor.global.fields.insert(
            field,
            FieldValue {
                value,
                meta: ValueMeta::new(
                    Authority::Device,
                    Sync::Pending,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
    }

    /// The Talkback source change cell law.
    ///
    /// The old source loses its hardware routing and returns to the input
    /// Main default.  The new source starts at 0/0/0 on every destination.
    /// This is the measured 0x0028 side effect.
    fn monitor_talk_source_cells(&mut self, old: Option<usize>, new: Option<usize>) {
        let block = serialize::BLOCK_SOURCE_INPUT;
        let inputs = self.device.inputs().len();
        let outputs = self.device.outputs().len();
        let group = self.group_fanout;
        let solo = self.solo_group_fanout;
        self.group_fanout = true;
        self.solo_group_fanout = true;
        if let Some(old) = old.filter(|source| *source < inputs) {
            for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                self.run_cell_laws(block, old, dest, 0, -300.0);
            }
            let cell = self.cell(block, old, 0);
            self.set_cell(
                block,
                old,
                0,
                Self::main_default(block, 0),
                cell.pan,
                cell.flags,
            );
            self.sync_main_cell(block, old);
        }
        if let Some(new) = new.filter(|source| *source < inputs) {
            for dest in HARDWARE_DESTINATION_BASE..HARDWARE_DESTINATION_BASE + outputs {
                for field in 0..=2 {
                    self.run_cell_laws(block, new, dest, field, 0.0);
                }
            }
            self.set_cell(block, new, 0, 0.0, 0.0, 0.0);
            self.sync_main_cell(block, new);
        }
        self.group_fanout = group;
        self.solo_group_fanout = solo;
    }

    /// The Listenback source change cell law.
    ///
    /// The old source rebuilds its Main display.  The new source Main level
    /// is written to 0.0.  No hardware cell is touched.
    fn monitor_listen_source_cells(&mut self, old: Option<usize>, new: Option<usize>) {
        let block = serialize::BLOCK_SOURCE_INPUT;
        let inputs = self.device.inputs().len();
        if let Some(old) = old.filter(|source| *source < inputs) {
            self.recompute_main_source(block, old);
        }
        if let Some(new) = new.filter(|source| *source < inputs) {
            let cell = self.cell(block, new, 0);
            self.set_cell(block, new, 0, 0.0, cell.pan, cell.flags);
            self.sync_main_cell(block, new);
        }
    }

    /// Refresh the monitor paths and globals from the device settings.
    fn sync_monitor_state(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        mixer_projection::project_monitor(self.device.as_device(), profile, &mut self.state);
    }

    fn write_monitor_inner(&mut self, property: u16, value: f32) -> bool {
        let on = value >= 0.5;
        // Reverb and Echo are block-3 properties 0x2c..0x40.  They are
        // served as ordinary settings records and also drive the device DSP.
        // The served value is kept in the extra store so a write wins over
        // the descriptor default; `default_block3` stays the reset baseline.
        if (0x2c..=0x40).contains(&property) {
            let updated = if property <= 0x39 {
                let mut reverb = self.device.settings().reverb.unwrap_or_default();
                if totalcontrol_core::presets::set_reverb_property(&mut reverb, property, value) {
                    self.device.settings_mut().reverb = Some(reverb);
                    let _ = self.device.submit_now(WriteOp::Reverb(reverb));
                    true
                } else {
                    false
                }
            } else {
                let mut echo = self.device.settings().echo.unwrap_or_default();
                if totalcontrol_core::presets::set_echo_property(&mut echo, property, value) {
                    self.device.settings_mut().echo = Some(echo);
                    let _ = self.device.submit_now(WriteOp::Echo(echo));
                    true
                } else {
                    false
                }
            };
            return updated;
        }
        if let Some((kind, group)) = crate::groups::GroupKind::from_flag_property(property) {
            return self.set_group_flag(kind, group, on);
        }
        if property == 0x000f {
            self.groups.set_global_enabled(on);
            return true;
        }
        match property {
            // Meter pre/post: no served profile reports the capability, so
            // the record is not served and a set is consumed without
            // state, as on a host unit without the capability.  The
            // registration use of the same key is the session layer's.
            0x001e => true,
            0x0010 => self.device.submit_now(WriteOp::SpeakerBLinked(on)).is_ok(),
            0x0011 => {
                self.monitor_assignment_law(property, value)
                    && self.monitor_link_law(property, value)
                    && self.monitor_cue_law(property, value)
                    && self.monitor_protection_law(property, value)
            }
            0x0012 => {
                self.monitor_assignment_law(property, value)
                    && self.monitor_link_law(property, value)
                    && self.monitor_protection_law(property, value)
            }
            0x0013..=0x0016 => {
                self.monitor_assignment_law(property, value)
                    && self.monitor_link_law(property, value)
                    && self.monitor_cue_law(property, value)
                    && self.monitor_protection_law(property, value)
            }
            0x0017 => self.device.submit_now(WriteOp::SpeakerB(on)).is_ok(),
            0x0018 => {
                // The cued output channel, as a display channel on the
                // wire (-1 = none). Activating it runs the cue action;
                // the output PFL leaf (block 2, 0x000a) alone only
                // stores the leaf and never activates.
                if value < 0.0 {
                    match self.device.cue() {
                        Some(index) => {
                            self.set_output_cue(index, false) == WriteOutcome::Acked
                        }
                        None => true,
                    }
                } else {
                    let index = display_to_internal(
                        self.device.as_device(),
                        value.round() as usize,
                    );
                    self.set_output_cue(index, true) == WriteOutcome::Acked
                }
            }
            0x0019 => self.monitor_cue_law(property, value),
            0x001a => {
                // Single owner for Dim scaling: the device op captures,
                // scales and restores both Main/Speaker B sides.  The
                // server must not pre-offset any fader here; doing so
                // polluted the device's saved capture with an already
                // dimmed left level and ratcheted it down every cycle.
                // The amount is the configured Dim amount; a following
                // 0x001b record adjusts an engaged Dim to a new amount.
                let amount = self.device.settings().dim_amount_db;
                self.device
                    .submit_now(WriteOp::DimWith { on, amount_db: amount })
                    .is_ok()
            }
            0x0023 => {
                self.pfl_mode = on;
                // Switching PFL Mode does not retroactively flag the
                // cells of already-engaged PFL channels; flagging happens
                // at engage time only.
                self.device
                    .submit_now(WriteOp::PflMode {
                        pfl: self.pfl_mode,
                        exclusive: self.pfl_exclusive,
                    })
                    .is_ok()
            }
            0x0041 => {
                self.pfl_exclusive = on;
                self.device
                    .submit_now(WriteOp::PflMode {
                        pfl: self.pfl_mode,
                        exclusive: self.pfl_exclusive,
                    })
                    .is_ok()
            }
            0x001b => {
                let dim = self.device.settings().dim;
                self.device
                    .submit_now(WriteOp::DimWith {
                        on: dim,
                        amount_db: value,
                    })
                    .is_ok()
            }
            0x001f => self.device.submit_now(WriteOp::MainRecall(value)).is_ok(),
            0x0020 => self.device.submit_now(WriteOp::MuteFx(on)).is_ok(),
            0x0022 => self.device.submit_now(WriteOp::Mono(on)).is_ok(),
            0x0027 => {
                // Talkback enable is forced off while no talk source is
                // assigned (the 0x28 leaf guard, as for External Input).
                let on = on && self.device.settings().talk_channel.is_some();
                let config = self.talkback_config();
                self.device
                    .submit_now(WriteOp::Talkback { on, config })
                    .is_ok()
            }
            0x0028 => {
                self.device.settings_mut().talk_channel = (value >= 0.0).then_some(value as usize);
                true
            }
            0x0029 => {
                self.device.settings_mut().listen_channel =
                    (value >= 0.0).then_some(value as usize);
                true
            }
            0x002a => {
                self.device.settings_mut().talkback_dim_db = value.clamp(-65.0, 0.0);
                true
            }
            0x002b => {
                self.device.settings_mut().listenback_dim_db = value.clamp(-65.0, 0.0);
                true
            }
            0x0024 => {
                // Forced off while no external source is assigned (see
                // `monitor_global_store`).
                self.ext_in.0 = on && self.ext_in.1.is_some();
                self.device
                    .submit_now(WriteOp::ExternalInput {
                        on: self.ext_in.0,
                        source: self.ext_in.1,
                        gain_db: self.ext_in.2,
                    })
                    .is_ok()
            }
            0x0025 => {
                self.ext_in.1 = (value >= 0.0).then_some(value as usize);
                self.device
                    .submit_now(WriteOp::ExternalInput {
                        on: self.ext_in.0,
                        source: self.ext_in.1,
                        gain_db: self.ext_in.2,
                    })
                    .is_ok()
            }
            0x0026 => {
                self.ext_in.2 = value;
                self.device
                    .submit_now(WriteOp::ExternalInput {
                        on: self.ext_in.0,
                        source: self.ext_in.1,
                        gain_db: self.ext_in.2,
                    })
                    .is_ok()
            }
            _ => false,
        }
    }

    /// Store one group enable flag and apply its host override.
    fn set_group_flag(
        &mut self,
        kind: crate::groups::GroupKind,
        group: usize,
        on: bool,
    ) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Group, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        let before = self.state.clone();
        let mut handled = false;
        for law in order {
            match law {
                LawId::GroupFlag => {
                    handled = self.set_group_flag_inner(kind, group, on);
                }
                LawId::GroupMute => {
                    if kind == crate::groups::GroupKind::Mute {
                        self.group_mute_law();
                    }
                }
                LawId::GroupMembership => {}
                LawId::GroupGlobal => {}
                other => log::warn!("Group row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Group, &before);
        handled
    }

    fn set_group_flag_inner(
        &mut self,
        kind: crate::groups::GroupKind,
        group: usize,
        on: bool,
    ) -> bool {
        if self.groups.flag(kind, group) == on {
            return true;
        }
        self.groups.set_flag(kind, group, on);
        true
    }

    /// Replace one group's membership.  A membership change in an enabled
    /// mute group re-applies the override.
    pub fn set_group_members(
        &mut self,
        kind: crate::groups::GroupKind,
        group: usize,
        members: std::collections::BTreeSet<crate::mixer_model::ChannelId>,
    ) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Group, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        let before = self.state.clone();
        let mut handled = false;
        for law in order {
            match law {
                LawId::GroupMembership => {
                    handled = self.group_membership_law(kind, group, members.clone());
                }
                LawId::GroupMute => {
                    if kind == crate::groups::GroupKind::Mute && self.groups.flag(kind, group) {
                        self.group_mute_law();
                    }
                }
                LawId::GroupFlag => {}
                LawId::GroupGlobal => {}
                other => log::warn!("Group row contains an unsupported law: {other:?}"),
            }
        }
        self.finish_law_transition(TransitionKind::Group, &before);
        handled
    }

    /// `GroupMembership`: replace one group's member set.
    fn group_membership_law(
        &mut self,
        kind: crate::groups::GroupKind,
        group: usize,
        members: std::collections::BTreeSet<crate::mixer_model::ChannelId>,
    ) -> bool {
        if group >= crate::groups::GROUP_COUNT {
            return false;
        }
        self.groups.set_members(kind, group, members);
        true
    }

    /// `GroupMute`: apply the mute-group override to the device leaves.
    fn group_mute_law(&mut self) {
        self.apply_mute_group_override();
    }

    /// Add or remove one channel from the shift-click global fader group.
    /// Returns true when the channel is now a member.
    pub fn toggle_global_fader_member(
        &mut self,
        channel: crate::mixer_model::ChannelId,
    ) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Group, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        if !order.contains(&LawId::GroupGlobal) {
            log::warn!("Group row has no GroupGlobal law");
            return false;
        }
        let before = self.state.clone();
        let mut result = false;
        for law in order {
            if law == LawId::GroupGlobal {
                result = self.group_global_toggle_law(channel);
            }
        }
        self.finish_law_transition(TransitionKind::Group, &before);
        result
    }

    /// Turn the global fader master on or off.  An empty group stays off.
    pub fn set_global_fader_enabled(&mut self, on: bool) -> bool {
        let Some(order) =
            compiled_law_order(TransitionKind::Group, Direction::Any, LawContext::ANY)
        else {
            return false;
        };
        if !order.contains(&LawId::GroupGlobal) {
            log::warn!("Group row has no GroupGlobal law");
            return false;
        }
        let before = self.state.clone();
        let mut result = false;
        for law in order {
            if law == LawId::GroupGlobal {
                result = self.group_global_enabled_law(on);
            }
        }
        self.finish_law_transition(TransitionKind::Group, &before);
        result
    }

    /// `GroupGlobal`: add or remove one shift-click member.
    fn group_global_toggle_law(
        &mut self,
        channel: crate::mixer_model::ChannelId,
    ) -> bool {
        self.groups.toggle_global_member(channel)
    }

    /// `GroupGlobal`: turn the shift-click fader master on or off.
    fn group_global_enabled_law(&mut self, on: bool) -> bool {
        self.groups.set_global_enabled(on);
        self.groups.global_enabled()
    }

    /// The model channel identity for one device channel.
    fn model_channel_id(
        &self,
        block: u8,
        index: usize,
    ) -> Option<crate::mixer_model::ChannelId> {
        let profile = mixer_profile::for_device(self.device.as_device());
        match block {
            serialize::BLOCK_SOURCE_INPUT => {
                mixer_projection::family_id(profile, Family::Input, index)
            }
            serialize::BLOCK_SOURCE_PLAYBACK => {
                mixer_projection::family_id(profile, Family::Playback, index)
            }
            serialize::BLOCK_SOURCE_OUTPUT => {
                mixer_projection::output_id(self.device.as_device(), profile, index)
            }
            _ => None,
        }
    }

    fn family_bool(&self, family: Family, index: usize, field: FieldId) -> Option<bool> {
        match family {
            Family::Input => self.input_bool(index, field),
            Family::Playback => self.playback_bool(index, field),
            Family::Output => self.output_bool(index, field),
        }
    }

    fn model_bool(
        &self,
        id: crate::mixer_model::ChannelId,
        field: FieldId,
    ) -> Option<bool> {
        self.state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&field))
            .and_then(|entry| match entry.value {
                Value::Bool(value) => Some(value),
                _ => None,
            })
    }

    /// Write the effective mute of every channel.  The served individual
    /// value stays in the model; the device holds the OR with the enabled
    /// mute groups.
    fn apply_mute_group_override(&mut self) {
        let profile = mixer_profile::for_device(self.device.as_device());
        for (family, block, count) in [
            (
                Family::Input,
                serialize::BLOCK_SOURCE_INPUT,
                self.device.inputs().len(),
            ),
            (
                Family::Playback,
                serialize::BLOCK_SOURCE_PLAYBACK,
                self.device.playbacks().len(),
            ),
            (
                Family::Output,
                serialize::BLOCK_SOURCE_OUTPUT,
                self.device.outputs().len(),
            ),
        ] {
            for index in 0..count {
                let Some(id) = self.model_channel_id(block, index) else {
                    continue;
                };
                let Some(individual) = self
                    .model_bool(id, FieldId::Mute)
                    .or_else(|| self.family_bool(family, index, FieldId::Mute))
                else {
                    continue;
                };
                let expected = individual || self.groups.mute_override(id);
                if self.family_bool(family, index, FieldId::Mute) == Some(expected) {
                    continue;
                }
                let Some(row) = crate::driver_map::for_profile(profile)
                    .row(family, FieldId::Mute)
                    .copied()
                else {
                    continue;
                };
                if matches!(
                    row.write,
                    crate::driver_map::DeviceWrite::Unsupported
                        | crate::driver_map::DeviceWrite::Open
                ) {
                    continue;
                }
                let Some(channel) = self.channel(block, index) else {
                    continue;
                };
                let plan = WritePlan::set_channel(
                    family,
                    FieldId::Mute,
                    channel,
                    Value::Bool(expected),
                    row,
                );
                let outcome = self.device.submit(&plan).0;
                let actual = self.family_bool(family, index, FieldId::Mute);
                self.reconcile_channel_bool_with(
                    id,
                    FieldId::Mute,
                    individual,
                    expected,
                    outcome,
                    actual,
                );
            }
        }
    }

    /// Decode a block-5 preset action value.
    ///
    /// `value = group * 1_000_000 + channel * 1000 + family * 100 + slot`
    /// for store and recall, and the same shape with a one-based factory
    /// index for the factory action (`apply_set_body` case 10/11/12).
    fn preset_action(value: f32) -> (u8, usize, u8, u8) {
        let raw = value.round().max(0.0) as i64;
        let group = (raw / 1_000_000).min(2) as u8;
        let channel = ((raw % 1_000_000) / 1000) as usize;
        let family = ((raw % 1000) / 100) as u8;
        let slot = (raw % 100) as u8;
        (group, channel, family, slot)
    }

    fn preset_family(family: u8) -> Option<&'static totalcontrol_core::presets::PresetFamily> {
        totalcontrol_core::presets::PRESET_FAMILIES
            .iter()
            .find(|entry| entry.family == family)
    }

    /// One block-3 value in state units: the stored value first, then the
    /// descriptor default.
    fn block3_value(&self, property: u16) -> f32 {
        if let Some(field) = serialize::monitor_field(property) {
            if let Some(value) = self
                .state
                .monitor
                .global
                .fields
                .get(&field)
                .and_then(|entry| match entry.value {
                    crate::mixer_model::Value::Bool(on) => Some(if on { 1.0 } else { 0.0 }),
                    crate::mixer_model::Value::Number(number) => Some(number),
                    _ => None,
                })
            {
                return value;
            }
        }
        let key = serialize::block3_key(property);
        if let Some((_, value)) = self.extra.iter().rev().find(|(stored, _)| *stored == key) {
            return value_f32(value);
        }
        serialize::default_block3(self.device.as_device())
            .into_iter()
            .find(|(stored, _)| *stored == key)
            .map(|(_, value)| value_f32(&value))
            .unwrap_or(0.0)
    }

    /// Read one preset property from the live model.
    fn preset_read(&self, group: u8, channel: usize, family: u8, property: u16) -> Option<f32> {
        match family {
            0 | 1 => match group {
                0 => self
                    .device
                    .inputs()
                    .get(channel)
                    .and_then(|input| reset_defaults::read_input(input, property)),
                1 => self
                    .device
                    .playbacks()
                    .get(channel)
                    .and_then(|playback| reset_defaults::read_playback(playback, property)),
                2 => self
                    .device
                    .outputs()
                    .get(channel)
                    .and_then(|output| reset_defaults::read_output(output, property, channel % 2)),
                _ => None,
            },
            2 | 3 => Some(self.block3_value(property)),
            // Room EQ is not part of the UCX output strip.
            _ => None,
        }
    }

    /// Write one preset property into the live model.
    fn preset_write(&mut self, group: u8, channel: usize, family: u8, property: u16, value: f32) {
        match family {
            0 | 1 => {
                let written = match group {
                    0 => self
                        .device
                        .inputs_mut()
                        .get_mut(channel)
                        .map(|input| reset_defaults::write_input(input, property, value))
                        .unwrap_or(false),
                    1 => self
                        .device
                        .playbacks_mut()
                        .get_mut(channel)
                        .map(|playback| reset_defaults::write_playback(playback, property, value))
                        .unwrap_or(false),
                    2 => self
                        .device
                        .outputs_mut()
                        .get_mut(channel)
                        .map(|output| {
                            reset_defaults::write_output(output, property, value, channel % 2)
                        })
                        .unwrap_or(false),
                    _ => false,
                };
                if written {
                    self.sync_dsp(group, channel);
                }
            }
            2 | 3 => {
                let _ = self.write(serialize::block3_key(property), f32_value(value));
            }
            _ => {}
        }
    }

    /// Store the live effect values of one family into a preset slot.
    fn store_preset(&mut self, value: f32) {
        let (group, channel, family, slot) = Self::preset_action(value);
        let Some(entry) = Self::preset_family(family) else {
            return;
        };
        if slot >= 16 {
            return;
        }
        let mut stored = std::collections::BTreeMap::new();
        for &property in entry.properties {
            if let Some(current) = self.preset_read(group, channel, family, property) {
                stored.insert(property, current);
            }
        }
        self.presets.insert((family, slot), stored);
    }

    /// Recall one preset slot into the live effect values.
    fn recall_preset(&mut self, value: f32) {
        let (group, channel, family, slot) = Self::preset_action(value);
        let Some(stored) = self.presets.get(&(family, slot)).cloned() else {
            return;
        };
        for (property, value) in stored {
            self.preset_write(group, channel, family, property, value);
        }
    }

    /// Apply one one-based factory preset slot from the static table.
    fn factory_preset(&mut self, value: f32) {
        let (group, channel, family, index) = Self::preset_action(value);
        let Some(entry) = Self::preset_family(family) else {
            return;
        };
        if index == 0 || index > 16 {
            return;
        }
        let slot = (index - 1) as usize;
        for (position, &property) in entry.properties.iter().enumerate() {
            let value = entry.factory[position][slot];
            self.preset_write(group, channel, family, property, value);
        }
    }

    fn channel(&self, block: u8, index: usize) -> Option<ChannelId> {
        match block {
            0 if index < self.device.inputs().len() => Some(ChannelId::Input(index)),
            1 if index < self.device.playbacks().len() => Some(ChannelId::Playback(index)),
            2 if index < self.device.outputs().len() => Some(ChannelId::Output(index)),
            _ => None,
        }
    }
}

/// The private record key of one preset-pool entry.  The element selects
/// block 7, which no client record uses, and the property packs the family,
/// slot and property-list index.  These records are written to the live state
/// file and never served to a client.
/// The digital-input lock state, one entry per reporting input.
fn input_sync_json<D: RmeDevice>(device: &D) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = device
        .input_sync_status()
        .iter()
        .flatten()
        .map(|sync| {
            let input = match sync.input {
                totalcontrol_core::device::SyncInput::SpdifCoax => "spdif_coax",
                totalcontrol_core::device::SyncInput::Optical => "optical",
                totalcontrol_core::device::SyncInput::WordClock => "word_clock",
            };
            serde_json::json!({
                "input": input,
                "lock": sync.lock,
                "sync": sync.sync,
                "rate": sync.rate,
            })
        })
        .collect();
    serde_json::Value::Array(rows)
}

/// The device facts and audio settings one settings dialog shows.
fn audio_snapshot<D: RmeDevice>(device: &D) -> serde_json::Value {
    let settings = device.settings();
    let caps = device.capabilities();
    let profile = mixer_profile::for_device(device);
    let line_in_ref_58 = if profile.model == "Fireface UC" {
        settings.line_in_ref
    } else {
        settings.line_in_ref_58
    };
    serde_json::json!({
        "model": device.model_name(),
        "serial": device.serial_number(),
        "firmware": device.firmware_version(),
        "personality": device.personality_label(),
        "card_id": device.card_id(),
        "clock_source": settings.clock_source,
        "clock_sources": settings.clock_sources,
        "sample_rate": settings.sample_rate,
        "current_rate": device.device_rate(),
        "sample_rates": device.sample_rates(),
        "word_clock_termination": settings.word_clock_termination,
        "word_clock_single_speed": settings.word_clock_single_speed,
        "spdif_professional": settings.spdif_professional,
        "input_sync": input_sync_json(device),
        "pitch_percent": settings.pitch_percent,
        "line_in_ref": settings.line_in_ref,
        "line_in_ref_58": line_in_ref_58,
        "line_out_ref": settings.line_out_ref,
        "phones_ref": settings.phones_ref,
        "diagnostics": device
            .transport_diagnostics()
            .and_then(|diagnostics| serde_json::to_value(diagnostics).ok())
            .unwrap_or(serde_json::Value::Null),
        "width": settings.width,
        "an12": settings.an12,
        "input_link": settings.input_link,
        "eq_for_record": settings.eq_for_record,
        "optical_out_spdif": settings.optical_out_spdif,
        "caps": {
            "protocol_features": caps.protocol_features,
            "pitch": caps.pitch,
            "width": caps.width,
            "an12": caps.an12,
            "input_link": caps.input_link,
            "eq_for_record": caps.eq_for_record,
            "optical_out": caps.optical_out,
            "word_clock_termination": caps.word_clock_termination,
        },
    })
}

fn preset_record_key(family: u8, slot: u8, index: u8) -> Key {
    let property = 0x2000u16
        + (family as u16) * 0x400
        + (slot as u16) * 0x20
        + index as u16;
    let [prop_lo, prop_hi] = property.to_le_bytes();
    [prop_lo, prop_hi, 0x00, 0x70]
}

/// Decode a private preset-pool record key.
fn parse_preset_record_key(key: &Key) -> Option<(u8, u8, u8)> {
    if key[2] != 0x00 || key[3] != 0x70 {
        return None;
    }
    let property = u16::from_le_bytes([key[0], key[1]]);
    let payload = property.checked_sub(0x2000)?;
    let family = (payload / 0x400) as u8;
    let rest = payload % 0x400;
    let slot = (rest / 0x20) as u8;
    let index = (rest % 0x20) as u8;
    Some((family, slot, index))
}

/// Whether a set or state key has the odd parity the host requires.
fn key_has_odd_parity(key: &[u8; 4]) -> bool {
    key.iter().map(|byte| byte.count_ones()).sum::<u32>() % 2 == 1
}

/// Whether a record is a static channel status record.
///
/// The full-state serializer carries these records for every visible
/// channel, but the host never writes them as a delta: materialising a
/// channel adds them to the full state without announcing them.  `0x0032`
/// is an input record and `0x0033` is the group mask on any channel block.
fn is_static_status_record(key: &[u8; 4]) -> bool {
    let property = key[0] as u16 | (key[1] as u16) << 8;
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let block = (element >> 12) & 0x7;
    matches!(block, 0..=2) && property == 0x0032
}

/// The block-5 status index of a sample rate.
///
/// The client's rate table is 0=32k, 1=44.1k, 2=48k, 3=64k, 4=88.2k,
/// 5=96k, 6=128k, 7=176.4k, 8=192k.  A rate outside the table uses the
/// nearest entry.
fn sample_rate_index(rate: u32) -> f32 {
    const RATES: [u32; 9] = [
        32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 128_000, 176_400, 192_000,
    ];
    RATES
        .iter()
        .position(|&entry| entry == rate)
        .or_else(|| {
            RATES
                .iter()
                .enumerate()
                .min_by_key(|(_, &entry)| entry.abs_diff(rate))
                .map(|(index, _)| index)
        })
        .unwrap_or(2) as f32
}

/// The semantic DSP field of one channel property.
fn dsp_field(property: u16) -> Option<FieldId> {
    match property {
        0x0015 => Some(FieldId::LowCutEnabled),
        0x0016 => Some(FieldId::EqEnabled),
        0x0017 => Some(FieldId::LowCutSlope),
        0x0018 => Some(FieldId::LowCutFreq),
        0x0019 => Some(FieldId::EqBand1Freq),
        0x001a => Some(FieldId::EqBand1Q),
        0x001b => Some(FieldId::EqBand1Gain),
        0x001c => Some(FieldId::EqBand2Freq),
        0x001d => Some(FieldId::EqBand2Q),
        0x001e => Some(FieldId::EqBand2Gain),
        0x001f => Some(FieldId::EqBand3Freq),
        0x0020 => Some(FieldId::EqBand3Q),
        0x0021 => Some(FieldId::EqBand3Gain),
        0x0022 => Some(FieldId::EqBand1Type),
        0x0023 => Some(FieldId::EqBand3Type),
        0x0024 => Some(FieldId::AutoLevelEnabled),
        0x0025 => Some(FieldId::DynamicsEnabled),
        0x0026 => Some(FieldId::AutoMaxGain),
        0x0027 => Some(FieldId::AutoHeadroom),
        0x0028 => Some(FieldId::AutoRise),
        0x0029 => Some(FieldId::CompGain),
        0x002a => Some(FieldId::CompAttack),
        0x002b => Some(FieldId::CompRelease),
        0x002c => Some(FieldId::CompThreshold),
        0x002d => Some(FieldId::CompRatio),
        0x002e => Some(FieldId::ExpThreshold),
        0x002f => Some(FieldId::ExpRatio),
        _ => None,
    }
}

/// Whether a state record is a channel-pair link.
fn is_link_record(key: &[u8; 4]) -> bool {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let property = key[0] as u16 | (key[1] as u16) << 8;
    property == 0 && (element >> 12) & 0x7 <= 2
}

/// Whether a record is a Monitor assignment (block 3, `0x0011..0x0016`).
fn is_monitor_assignment_record(key: &[u8; 4]) -> bool {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let property = key[0] as u16 | (key[1] as u16) << 8;
    (element >> 12) & 0x7 == 3 && (0x0011..=0x0016).contains(&property)
}

/// Whether a record is a channel mute (property `0x0002`).
fn is_mute_record(key: &[u8; 4]) -> bool {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let property = key[0] as u16 | (key[1] as u16) << 8;
    property == 0x0002 && (element >> 12) & 0x7 <= 2
}

/// The order a saved record is applied in.
///
/// 1. Monitor assignments, so a link record is evaluated against the pair the
///    saved state actually assigns.
/// 2. Mutes, so a muted source receives no device send during the load.
/// 3. Links, so the cell normalisation sees the saved pair topology.
/// 4. Cell pans, then levels: a pan edit drops the per-cell routing for its
///    pair, so the saved level must follow it.
fn load_rank(key: &[u8; 4]) -> u8 {
    if is_monitor_assignment_record(key) {
        0
    } else if is_mute_record(key) {
        1
    } else if is_link_record(key) {
        2
    } else if crate::state_map::cell_source_block(key).is_some() {
        match key[0] {
            1 => 3,
            0 => 4,
            _ => 5,
        }
    } else {
        6
    }
}

/// Destination 0 is the Main Out bus.  The hardware output pairs start at
/// destination 2, so pair `p` channel `s` is `2 + 2p + s`.
const HARDWARE_DESTINATION_BASE: usize = 2;

/// The wire destination of one projected output channel.
fn destination_wire_dest(
    profile: &DeviceProfile,
    destination: Destination,
) -> Option<usize> {
    match destination {
        Destination::Output(channel) => profile
            .output_display_order
            .iter()
            .position(|candidate| *candidate == channel)
            .map(|position| HARDWARE_DESTINATION_BASE + position),
        Destination::Main => None,
    }
}

/// Whether a state record is a Reset Mix command.
fn is_reset_command(key: &[u8; 4]) -> bool {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    if (element >> 12) & 0x7 != 5 {
        return false;
    }
    let property = key[0] as u16 | (key[1] as u16) << 8;
    property == 0x0005
}

/// Whether a state record is a Control Room action that writes a level.
///
/// A saved state stores the level the action produced, so loading it must
/// skip the action and keep the level record.
fn is_level_action(key: &[u8; 4]) -> bool {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    if (element >> 12) & 0x7 != 3 {
        return false;
    }
    let property = key[0] as u16 | (key[1] as u16) << 8;
    matches!(property, 0x001a | 0x001f)
}

/// A dB value as linear gain; the off sentinel is silence.
pub fn db_to_linear(db: f32) -> f32 {
    if db <= -300.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// The internal output pair for a Control Room assignment.  The client
/// sends the TotalMix output channel; the model stores the device pair.
fn monitor_pair<D: RmeDevice>(device: &D, value: f32) -> Option<usize> {
    if value < 0.0 {
        return None;
    }
    Some(display_to_internal(device, value as usize) / 2)
}

/// The Remote client's output channel for a device output channel.
fn internal_to_display(order: &[usize], internal_pair: usize) -> usize {
    order
        .iter()
        .position(|&pair| pair == internal_pair)
        .unwrap_or(internal_pair)
}

/// The device output channel for a Remote client output channel.
fn display_to_internal<D: RmeDevice>(device: &D, channel: usize) -> usize {
    let order = device.output_display_order();
    let pair = order.get(channel / 2).copied().unwrap_or(channel / 2);
    pair * 2 + channel % 2
}

/// A backend without a separate peak feed uses one level for both.
fn single_reading(levels: Vec<f32>) -> Vec<MeterReading> {
    levels
        .into_iter()
        .map(|level| (level, level, false))
        .collect()
}

fn linear_to_db(linear: f32) -> f32 {
    if linear <= 0.0 {
        meter::FLOOR_DB - 1.0
    } else {
        20.0 * linear.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::decode_records;

    /// The matrix block of a wire destination.
    fn wire_block<D: RmeDevice>(device: &D, dest: usize) -> usize {
        let internal = display_to_internal(device, dest - HARDWARE_DESTINATION_BASE);
        device.matrix_blocks_for_pair(internal / 2)[internal % 2]
    }

    /// The internal output pair of a wire destination.
    fn wire_pair<D: RmeDevice>(device: &D, dest: usize) -> usize {
        display_to_internal(device, dest - HARDWARE_DESTINATION_BASE) / 2
    }

    /// The display channel of an internal output pair.
    fn display_channel<D: RmeDevice>(device: &D, pair: usize) -> usize {
        internal_to_display(&device.output_display_order(), pair) * 2
    }

    #[test]
    fn an_acked_write_trusts_the_requested_value_over_a_lagging_read_back() {
        use crate::mixer_model::{ChannelState, FieldValue, ValueMeta};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device.as_device());
        let id = mixer_projection::family_id(&profile, Family::Output, 0).expect("output id");
        backend.state.channels.entry(id).or_default().fields.insert(
            FieldId::OutputFaderLevel,
            FieldValue {
                value: Value::Number(0.0),
                meta: ValueMeta::new(
                    Authority::Device,
                    Sync::Pending,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
        // Acked write whose read-back still shows the old device cache:
        // the requested value stands (poll reconciles later), instead of
        // substituting the stale read-back and oscillating.
        backend.reconcile_channel_number(id, FieldId::OutputFaderLevel, -20.0, WriteOutcome::Acked, Some(0.0));
        let field = &backend.state.channels[&id].fields[&FieldId::OutputFaderLevel];
        assert_eq!(field.value, Value::Number(-20.0));
        assert_eq!(field.meta.sync, Sync::InSync);
        // A rejected write still substitutes the read-back as Divergent.
        backend.reconcile_channel_number(id, FieldId::OutputFaderLevel, -30.0, WriteOutcome::Rejected, Some(-20.0));
        let field = &backend.state.channels[&id].fields[&FieldId::OutputFaderLevel];
        assert_eq!(field.value, Value::Number(-20.0));
        assert_eq!(field.meta.sync, Sync::Divergent);
    }

    #[test]
    fn the_mock_backend_serves_a_blob() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let blob = backend.blob();
        let records = decode_records(&blob);
        assert!(records.len() > 100, "{} records", records.len());
        assert_eq!(blob.len(), records.len() * 8);
    }

    #[test]
    fn the_session_registration_is_not_in_the_served_state() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.load_state(&[
            (crate::udp::SESSION_KEY, f32_value(0.0)),
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
        ]);
        let records = decode_records(&backend.blob());
        assert!(
            !records
                .iter()
                .any(|(key, _)| *key == crate::udp::SESSION_KEY),
            "the registration command must not become state"
        );
    }

    #[test]
    fn the_loaded_state_sequence_is_preserved() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.load_state(&[
            (SEQUENCE_KEY, f32_value(41.0)),
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
        ]);
        let records = decode_records(&backend.blob());
        let sequence = records
            .iter()
            .find(|(key, _)| *key == SEQUENCE_KEY)
            .map(|(_, value)| value_f32(value));
        assert_eq!(sequence, Some(41.0));
    }

    #[test]
    fn a_state_fetch_id_is_separate_from_the_state_sequence() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let value = |records: &[Record], key: Key| {
            records
                .iter()
                .find(|(candidate, _)| *candidate == key)
                .map(|(_, value)| value_f32(value))
        };
        let first = decode_records(&backend.blob_with_session_id(7));
        let second = decode_records(&backend.blob_with_session_id(8));
        assert_eq!(value(&first, SESSION_ID_KEY), Some(7.0));
        assert_eq!(value(&second, SESSION_ID_KEY), Some(8.0));
        assert_eq!(
            value(&first, SEQUENCE_KEY),
            value(&second, SEQUENCE_KEY),
            "the state sequence does not change with a fetch"
        );
    }

    #[test]
    fn output_meter_slots_keep_the_device_row_order() {
        // The device reports AN 1/2 first and Phones fourth.  The frame keeps
        // that order, so slot 0 carries AN 1/2 and slot 6 carries PH 7/8.
        let mut readings = Vec::new();
        for step in 0..8 {
            let db = -10.0 - step as f32 * 10.0;
            readings.push((db_to_linear(db), db_to_linear(db), false));
        }
        let mut words = [0u32; meter::SLOTS];
        fill_output_meters(&mut words, &readings);

        for (slot, expected) in [-10.0f32, -20.0, -30.0, -40.0, -50.0, -60.0, -70.0, -80.0]
            .into_iter()
            .enumerate()
        {
            let word = words[2 * meter::BANK_SLOTS + slot];
            assert!(
                (meter::peak_db(word) - expected).abs() < 0.05,
                "slot {slot} reads {} dB, expected {expected} dB",
                meter::peak_db(word)
            );
        }
    }

    #[test]
    fn a_cell_solo_record_solos_the_source() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 4, 2, 0);
        assert_eq!(key, [0x02, 0x04, 0x00, 0x40]);

        let pair = wire_pair(backend.device(), 4);
        let changed = backend.apply(&[(key, f32_value(64.0))]);
        assert_eq!(changed, vec![(key, f32_value(64.0))]);
        assert!(backend.device_mut().solo_at(ChannelId::Input(0), pair).unwrap());
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&cell_key(0, 4, 2, 0)], f32_value(64.0));
        assert_eq!(blob[&cell_key(0, 2, 2, 0)], f32_value(0.0));

        let changed = backend.apply(&[(key, f32_value(0.0))]);
        assert_eq!(changed, vec![(key, f32_value(0.0))]);
        assert!(!backend.device_mut().solo_at(ChannelId::Input(0), pair).unwrap());
    }

    #[test]
    fn a_tc_client_solo_batch_reaches_the_device_and_the_blob() {
        // The exact records the TC GUI sends for S on input 3
        // while its Phones submix (internal pair 0, display
        // destination blocks 6 and 7, wire dest bytes 8 and 9)
        // is shown.  The pair is linked, so the served blob
        // carries the flag on the base block only; that single
        // record is what a TotalMix client receives and shows
        // in its Phones view.
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let base = cell_key(2, 8, 2, 0);
        let right = cell_key(2, 9, 2, 0);
        assert_eq!(base, [0x02, 0x08, 0x02, 0xc0]);
        assert_eq!(right, [0x02, 0x09, 0x02, 0x40]);
        let changed = backend.apply(&[(base, f32_value(64.0)), (right, f32_value(64.0))]);
        assert_eq!(changed, vec![(base, f32_value(64.0))]);
        assert!(backend.device_mut().solo_at(ChannelId::Input(2), 0).unwrap());
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&base], f32_value(64.0));
    }

    #[test]
    fn a_playback_cell_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 10, 0, 1);
        assert_eq!(key, [0x00, 0x0a, 0x00, 0xc1]);

        let changed = backend.apply(&[(key, f32_value(-6.0))]);
        assert_eq!(changed, vec![(key, f32_value(-6.0))]);
        // Destination 10 is hardware channel 8: pair 4 left, block 8.
        let gain = backend
            .device()
            .matrix_cell(ChannelId::Playback(0), 8)
            .expect("playback cell is routed");
        assert!((gain - db_to_linear(-6.0)).abs() < 0.001);
    }

    #[test]
    fn a_playback_cell_write_owns_the_model_leaf() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 10, 0, 1);
        let changed = backend.apply(&[(key, f32_value(-6.0))]);
        assert_eq!(changed, vec![(key, f32_value(-6.0))]);

        let profile = mixer_profile::for_device(backend.device());
        let source = mixer_projection::family_id(profile, Family::Playback, 0)
            .expect("playback 0");
        let destination = Destination::Output(profile.output_display_order[8]);
        let cell = backend
            .state
            .cells
            .get(&(Source::Channel(source), destination))
            .expect("model playback cell");
        assert_eq!(cell.level.value, Value::Number(-6.0));
        assert_eq!(cell.level.meta.sync, Sync::InSync);
        assert_eq!(
            served_records(&backend.blob()).get(&key),
            Some(&f32_value(-6.0))
        );
    }

    #[test]
    fn a_failed_cell_write_is_not_in_sync() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.reconcile_cells();
        let profile = mixer_profile::for_device(backend.device());
        let source = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let destination = Destination::Output(profile.output_display_order[0]);
        let key = (Source::Channel(source), destination);
        let cell = backend.state.cells.get_mut(&key).expect("model cell");
        cell.level.meta.sync = Sync::Pending;

        backend.reconcile_cell_from_device(Family::Input, 0, 2, WriteOutcome::TimedOut);
        let cell = backend.state.cells.get(&key).expect("model cell");
        assert_eq!(cell.level.meta.sync, Sync::Divergent);
    }

    #[test]
    fn an_output_phase_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 0);
        let key = channel_key(2, wire as u8, 0x0007, 0);
        let before = backend.output_bool(0, FieldId::Phase).expect("output phase");
        let target = !before;
        let value = f32_value(if target { 1.0 } else { 0.0 });
        let changed = backend.apply(&[(key, value)]);
        assert_eq!(changed, vec![(key, value)]);
        assert_eq!(backend.output_bool(0, FieldId::Phase), Some(target));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("output 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model output phase");
        assert_eq!(field.value, Value::Bool(target));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));
    }

    #[test]
    fn a_no_op_output_phase_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 0);
        let key = channel_key(2, wire as u8, 0x0007, 0);
        let before = backend.output_bool(0, FieldId::Phase).expect("output phase");
        let value = f32_value(if before { 1.0 } else { 0.0 });
        backend.apply(&[(key, value)]);
        let sequence = backend.sequence;
        let changed = backend.apply(&[(key, value)]);
        assert!(changed.is_empty(), "a no-op output phase emitted a delta");
        assert_eq!(backend.sequence, sequence);
    }

    #[test]
    fn a_device_originated_output_phase_updates_the_model() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.device().outputs()[0].phase_l;
        backend.device_mut().outputs_mut()[0].phase_l = !before;
        let _ = backend.poll_changes();

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("output 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model output phase");
        assert_eq!(field.value, Value::Bool(!before));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_timed_out_output_phase_is_not_in_sync() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("output 0");
        backend.reconcile_channel_bool(
            id,
            FieldId::Phase,
            true,
            WriteOutcome::TimedOut,
            Some(false),
        );
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model output phase");
        assert_eq!(field.value, Value::Bool(false));
        assert_eq!(field.meta.sync, Sync::Divergent);
    }

    #[test]
    fn an_output_fx_return_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 0);
        let key = channel_key(2, wire as u8, 0x0003, 0);
        let before = backend.output_number(0, FieldId::FxReturn).expect("FX return");
        let target = if (before - -12.0).abs() < 0.01 { -24.0 } else { -12.0 };
        let value = f32_value(target);
        let changed = backend.apply(&[(key, value)]);
        assert_eq!(changed, vec![(key, value)]);
        assert_eq!(backend.output_number(0, FieldId::FxReturn), Some(target));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("output 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::FxReturn))
            .expect("model FX return");
        assert_eq!(field.value, Value::Number(target));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));
        if backend.device().output_linked(0) {
            assert_eq!(
                backend.output_number(1, FieldId::FxReturn),
                Some(target),
                "a linked output pair keeps one FX return"
            );
        }
    }

    #[test]
    fn an_output_fx_return_above_zero_is_clamped() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 0);
        let key = channel_key(2, wire as u8, 0x0003, 0);
        backend.apply(&[(key, f32_value(6.0))]);
        assert_eq!(backend.output_number(0, FieldId::FxReturn), Some(0.0));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("output 0");
        let field = &backend.state.channels[&id].fields[&FieldId::FxReturn];
        assert_eq!(field.value, Value::Number(0.0));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_playback_phase_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(1, 0, 0x0007, 0);
        let before = backend.device().playbacks()[0].phase;
        let target = !before;
        let value = f32_value(if target { 1.0 } else { 0.0 });
        let changed = backend.apply(&[(key, value)]);
        assert_eq!(changed, vec![(key, value)]);
        assert_eq!(backend.device().playbacks()[0].phase, target);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 0)
            .expect("playback 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model playback phase");
        assert_eq!(field.value, Value::Bool(target));
        assert_eq!(field.meta.authority, Authority::Host);
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));
    }

    #[test]
    fn a_no_op_playback_phase_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(1, 0, 0x0007, 0);
        let before = backend.device().playbacks()[0].phase;
        let value = f32_value(if before { 1.0 } else { 0.0 });
        backend.apply(&[(key, value)]);
        let sequence = backend.sequence;
        let changed = backend.apply(&[(key, value)]);
        assert!(changed.is_empty(), "a no-op playback phase emitted a delta");
        assert_eq!(backend.sequence, sequence);
    }

    #[test]
    fn a_device_originated_playback_phase_updates_the_model() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.device().playbacks()[0].phase;
        backend.device_mut().playbacks_mut()[0].phase = !before;
        let _ = backend.poll_changes();

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 0)
            .expect("playback 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model playback phase");
        assert_eq!(field.value, Value::Bool(!before));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_playback_width_write_owns_the_model_and_cells() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.device_mut().set_playback_linked(2, true);
        let key = channel_key(1, 4, 0x0009, 0);
        let changed = backend.apply(&[(key, f32_value(0.5))]);
        assert_eq!(changed, vec![(key, f32_value(0.5))]);
        assert_eq!(backend.device().playbacks()[4].width, 0.5);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 4)
            .expect("playback 4");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Width))
            .expect("model width");
        assert_eq!(field.value, Value::Number(0.5));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&f32_value(0.5)));
    }

    #[test]
    fn a_playback_ms_write_owns_the_model_and_refreshes_cells() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.device_mut().set_playback_linked(2, true);
        let key = channel_key(1, 4, 0x0008, 0);
        let before = backend.device().playbacks()[4].ms_proc;
        let target = !before;
        let value = f32_value(if target { 1.0 } else { 0.0 });
        backend.apply(&[(key, value)]);
        assert_eq!(backend.device().playbacks()[4].ms_proc, target);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 4)
            .expect("playback 4");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::MsCoding))
            .expect("model M/S");
        assert_eq!(field.value, Value::Bool(target));
        assert_eq!(field.meta.sync, Sync::InSync);

        // The model cell set matches the refreshed device projection.
        let source = mixer_projection::family_id(profile, Family::Playback, 4)
            .expect("playback 4");
        let destination =
            Destination::Output(profile.output_display_order[0]);
        let projected = mixer_projection::projected_cell(
            backend.device(),
            profile,
            Family::Playback,
            4,
            destination,
        )
        .expect("projected cell");
        let cell = backend
            .state
            .cells
            .get(&(Source::Channel(source), destination))
            .expect("model cell");
        assert_eq!(cell.level.value, Value::Number(projected.0));
    }

    #[test]
    fn a_playback_fx_send_write_owns_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(1, 0, 0x000b, 0);
        let before = backend.device().playbacks()[0].fx_send_db;
        let target = if (before - -12.0).abs() < 0.01 { -24.0 } else { -12.0 };
        let value = f32_value(target);
        backend.apply(&[(key, value)]);
        assert_eq!(backend.device().playbacks()[0].fx_send_db, target);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 0)
            .expect("playback 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::FxSend))
            .expect("model FX send");
        assert_eq!(field.value, Value::Number(target));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));
    }

    #[test]
    fn an_output_mute_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 1);
        let key = channel_key(2, wire as u8, 0x0002, 0);
        let internal = display_to_internal(backend.device(), wire);
        let before = backend.output_bool(internal, FieldId::Mute).expect("mute");
        let target = !before;
        let value = f32_value(if target { 1.0 } else { 0.0 });
        backend.apply(&[(key, value)]);
        assert_eq!(
            backend.output_bool(internal, FieldId::Mute),
            Some(target)
        );

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, internal)
            .expect("output id");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model output mute");
        assert_eq!(field.value, Value::Bool(target));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));

        backend.apply(&[(key, f32_value(if before { 1.0 } else { 0.0 }))]);
        assert_eq!(backend.output_bool(internal, FieldId::Mute), Some(before));
    }

    #[test]
    fn an_output_fader_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 1);
        let internal = display_to_internal(backend.device(), wire);
        let key = fader_key(wire as u8, 0);
        let before = backend
            .output_number(internal, FieldId::OutputFaderLevel)
            .expect("fader");
        let target = if (before + 20.0).abs() < 0.1 { -12.0 } else { -20.0 };
        let value = f32_value(target);
        let changed = backend.apply(&[(key, value)]);
        assert!(!changed.is_empty());

        let actual = backend
            .output_number(internal, FieldId::OutputFaderLevel)
            .expect("fader");
        assert!((actual - target).abs() < 0.05);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, internal)
            .expect("output id");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::OutputFaderLevel))
            .expect("model fader");
        assert_eq!(field.meta.sync, Sync::InSync);
        match &field.value {
            Value::Number(db) => assert!((db - target).abs() < 0.05),
            other => panic!("fader is {other:?}"),
        }
    }

    #[test]
    fn a_playback_mute_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.device_mut().set_playback_linked(2, true);
        let key = channel_key(1, 4, 0x0002, 0);
        let before = backend.playback_bool(4, FieldId::Mute).expect("mute");
        let target = !before;
        let value = f32_value(if target { 1.0 } else { 0.0 });
        backend.apply(&[(key, value)]);
        assert_eq!(backend.playback_bool(4, FieldId::Mute), Some(target));
        assert_eq!(
            backend.playback_bool(5, FieldId::Mute),
            Some(target),
            "a linked pair mutes both sides"
        );

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Playback, 4)
            .expect("playback 4");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(target));
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&value));

        backend.apply(&[(key, f32_value(if before { 1.0 } else { 0.0 }))]);
        assert_eq!(backend.playback_bool(4, FieldId::Mute), Some(before));
    }

    #[test]
    fn a_playback_record_enable_is_refused_without_record_arm() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        // The UC profile has no record-arm feature: record enables are refused and the
        // stored flag stays off (the reference feature gate).
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let key = channel_key(1, 0, 0x000f, 0);
        let before = backend.playback_bool(0, FieldId::Record).expect("record");
        assert!(!before);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
        assert_eq!(backend.playback_bool(0, FieldId::Record), Some(before));
    }

    #[test]
    fn an_output_record_enable_is_refused_without_record_arm() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let wire = display_channel(backend.device(), 1);
        let internal = display_to_internal(backend.device(), wire);
        let key = channel_key(2, wire as u8, 0x000f, 0);
        let before = backend.output_bool(internal, FieldId::Record).expect("record");
        assert!(!before);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
        assert_eq!(backend.output_bool(internal, FieldId::Record), Some(before));
    }

    #[test]
    fn an_output_talkback_select_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let wire = display_channel(backend.device(), 1);
        let internal = display_to_internal(backend.device(), wire);
        let key = channel_key(2, wire as u8, 0x0011, 0);
        let before = backend
            .output_number(internal, FieldId::TalkbackSelect)
            .expect("talkback select");
        let target = if (before - 1.0).abs() < 0.01 { 2.0 } else { 1.0 };
        backend.apply(&[(key, f32_value(target))]);
        assert_eq!(
            backend.output_number(internal, FieldId::TalkbackSelect),
            Some(target)
        );

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, internal)
            .expect("output id");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::TalkbackSelect))
            .expect("model talkback select");
        assert_eq!(field.value, Value::Number(target));
        assert_eq!(field.meta.authority, Authority::Host);
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn an_output_fader_balance_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.device_mut().set_output_linked(1, true);
        let wire = display_channel(backend.device(), 1);
        let internal = display_to_internal(backend.device(), wire);
        let key = fader_key(wire as u8, 1);
        let before = backend
            .output_number(internal, FieldId::OutputFaderBalance)
            .expect("balance");
        let target = if before.abs() < 0.01 { 0.5 } else { -0.5 };
        backend.apply(&[(key, f32_value(target))]);
        assert!(
            (backend
                .output_number(internal, FieldId::OutputFaderBalance)
                .expect("balance")
                - target)
                .abs()
                < 0.02
        );

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, internal)
            .expect("output id");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::OutputFaderBalance))
            .expect("model fader balance");
        assert_eq!(field.meta.sync, Sync::InSync);
        match &field.value {
            Value::Number(value) => assert!((value - target).abs() < 0.02),
            other => panic!("balance is {other:?}"),
        }
    }

    #[test]
    fn a_linked_output_balance_write_reaches_both_members() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = 1;
        let _ = backend.device_mut().set_output_linked(pair, true);
        let wire = display_channel(backend.device(), pair);
        backend.apply(&[(fader_key(wire as u8, 1), f32_value(0.35))]);
        let left = display_to_internal(backend.device(), wire);
        let right = display_to_internal(backend.device(), wire + 1);
        for channel in [left, right] {
            let balance = backend
                .output_number(channel, FieldId::OutputFaderBalance)
                .expect("balance");
            assert!(
                (balance - 0.35).abs() < 0.02,
                "channel {channel} balance {balance}"
            );
        }
    }

    #[test]
    fn a_split_output_balance_write_leaves_the_other_mono_channel() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = 1;
        let _ = backend.device_mut().set_output_linked(pair, false);
        let wire_left = display_channel(backend.device(), pair);
        let wire_right = wire_left + 1;
        let left = display_to_internal(backend.device(), wire_left);
        let right = display_to_internal(backend.device(), wire_right);

        backend.apply(&[(fader_key(wire_left as u8, 1), f32_value(0.4))]);
        assert!(
            (backend
                .output_number(left, FieldId::OutputFaderBalance)
                .expect("left balance")
                - 0.4)
                .abs()
                < 0.02
        );
        assert!(
            backend
                .output_number(right, FieldId::OutputFaderBalance)
                .expect("right balance")
                .abs()
                < 0.02
        );

        backend.apply(&[(fader_key(wire_right as u8, 1), f32_value(-0.4))]);
        assert!(
            (backend
                .output_number(left, FieldId::OutputFaderBalance)
                .expect("left balance")
                - 0.4)
                .abs()
                < 0.02
        );
        assert!(
            (backend
                .output_number(right, FieldId::OutputFaderBalance)
                .expect("right balance")
                + 0.4)
                .abs()
                < 0.02
        );
    }

    #[test]
    fn an_output_relink_keeps_the_even_fader_and_balance() {
        use crate::record::f32_value;
        use crate::state_map::{channel_key, fader_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = 1;
        let _ = backend.device_mut().set_output_linked(pair, false);
        let wire_left = display_channel(backend.device(), pair);
        let wire_right = wire_left + 1;
        let left = display_to_internal(backend.device(), wire_left);
        let right = display_to_internal(backend.device(), wire_right);

        // The even member is quieter and its balance points the other way.
        backend.apply(&[(fader_key(wire_left as u8, 0), f32_value(-20.0))]);
        backend.apply(&[(fader_key(wire_right as u8, 0), f32_value(-10.0))]);
        backend.apply(&[(fader_key(wire_left as u8, 1), f32_value(0.5))]);
        backend.apply(&[(fader_key(wire_right as u8, 1), f32_value(-0.5))]);

        let link = channel_key(2, wire_left as u8, 0x0000, 0);
        backend.apply(&[(link, f32_value(1.0))]);
        assert!(backend.device().output_linked(pair));
        let level = backend
            .output_number(left, FieldId::OutputFaderLevel)
            .expect("linked level");
        assert!((level + 20.0).abs() < 0.05, "linked level {level}");
        for channel in [left, right] {
            let balance = backend
                .output_number(channel, FieldId::OutputFaderBalance)
                .expect("linked balance");
            assert!(
                (balance - 0.5).abs() < 0.02,
                "linked channel {channel} balance {balance}"
            );
        }

        // The next split reveals the same values on both members.
        backend.apply(&[(link, f32_value(0.0))]);
        for channel in [left, right] {
            let level = backend
                .output_number(channel, FieldId::OutputFaderLevel)
                .expect("split level");
            assert!(
                (level + 20.0).abs() < 0.05,
                "split channel {channel} level {level}"
            );
            let balance = backend
                .output_number(channel, FieldId::OutputFaderBalance)
                .expect("split balance");
            assert!(
                (balance - 0.5).abs() < 0.02,
                "split channel {channel} balance {balance}"
            );
        }
    }

    #[test]
    fn a_linked_source_cell_writes_both_channels() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let block = wire_block(backend.device(), 2);
        let key = cell_key(2, 2, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let left = backend
            .device()
            .matrix_cell(ChannelId::Input(2), block)
            .expect("left source is routed");
        let right = backend
            .device()
            .matrix_cell(ChannelId::Input(3), block + 1)
            .expect("right source is routed");
        assert!((left - db_to_linear(-6.0)).abs() < 0.001);
        assert!((right - db_to_linear(-6.0)).abs() < 0.001);
    }

    #[test]
    fn loading_a_document_keeps_hidden_split_cells_for_the_full_write() {
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = wire_pair(backend.device(), 4);
        backend
            .device_mut()
            .set_output_linked(pair, false)
            .expect("split the destination pair");
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("link the source pair");
        let dest = backend.input_mix_destination(pair);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest, -18.0, 0.0, 0.0);
        let document = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&document).expect("load");
        assert!(
            restored
                .cells
                .contains_key(&(serialize::BLOCK_SOURCE_INPUT, 1, (dest + 1) as u8)),
            "the hidden odd side must stay in the working store"
        );
    }

    #[test]
    fn a_stale_opaque_link_record_does_not_override_the_typed_link() {
        use totalcontrol_core::RmeDevice as _;

        let source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let state = source.persist_live_state();
        let mut document: serde_json::Value =
            serde_json::from_slice(&state).expect("typed document");
        // An old document can carry a link record in the opaque fallback.
        // The typed link store is authoritative; the stale record must not
        // split the pair.
        document["host"]["opaque"]
            .as_array_mut()
            .expect("opaque array")
            .push(serde_json::json!({
                "key": crate::state_map::channel_key(2, 6, 0x0000, 0),
                "value": crate::record::f32_value(0.0),
            }));
        let state = serde_json::to_vec(&document).expect("encode");

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&state).expect("load");
        assert!(
            restored.device().output_linked(0),
            "the stale opaque link split the typed pair"
        );
    }

    #[test]
    fn a_joined_source_into_a_split_destination_writes_one_source_per_side() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("link input pair 0");
        let split_pair = wire_pair(backend.device(), 4);
        backend
            .device_mut()
            .set_output_linked(split_pair, false)
            .expect("split the destination pair");
        let left_block = wire_block(backend.device(), 4);
        let right_block = wire_block(backend.device(), 5);
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-18.0))]);
        assert!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(0), left_block)
                .unwrap_or(0.0)
                > 0.0,
            "left source reaches the left block"
        );
        assert_eq!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(1), left_block)
                .unwrap_or(0.0),
            0.0,
            "the right source does not reach the left block"
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).level,
            -18.0,
            "the left source cell is updated"
        );
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 4).level,
            -18.0,
            "the right source cell at the left destination is not updated"
        );
        let expected = db_to_linear(-18.0 - 6.02);
        assert!(
            (backend
                .device()
                .split_source_fader(ChannelId::Input(0), left_block)
                .expect("left split fader")
                - expected)
                .abs()
                < 0.001,
            "the left source fader leaf is written"
        );
        assert!(
            backend
                .device()
                .split_source_fader(ChannelId::Input(1), left_block)
                .is_none(),
            "the right source fader leaf is not written"
        );

        backend.apply(&[(cell_key(0, 5, 0, 0), f32_value(-18.0))]);
        assert!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(1), right_block)
                .unwrap_or(0.0)
                > 0.0,
            "right source reaches the right block"
        );
        assert_eq!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(0), right_block)
                .unwrap_or(0.0),
            0.0,
            "the left source does not reach the right block"
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 5).level,
            -18.0,
            "the pair base cell carries the right side value"
        );
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 5).level,
            -18.0,
            "the hidden odd cell is not the served value"
        );
        assert!(
            (backend
                .device()
                .split_source_fader(ChannelId::Input(1), right_block)
                .expect("right split fader")
                - expected)
                .abs()
                < 0.001,
            "the right source fader leaf is written"
        );
        assert!(
            backend
                .device()
                .split_source_fader(ChannelId::Input(0), right_block)
                .is_none(),
            "the left source fader leaf is not written"
        );
    }

    #[test]
    fn a_split_destination_pan_is_stored_without_a_device_write() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        let split_pair = wire_pair(backend.device(), 4);
        backend
            .device_mut()
            .set_output_linked(split_pair, false)
            .expect("split the destination pair");
        let block = wire_block(backend.device(), 4);
        backend
            .device_mut()
            .set_pair_block_balance(ChannelId::Input(0), block, 42)
            .expect("stored balance");
        backend.apply(&[(cell_key(0, 4, 1, 0), f32_value(0.5))]);
        assert_eq!(
            backend
                .device()
                .pair_block_balance(ChannelId::Input(0), block),
            Some(42),
            "the split cell pan is not written to the device"
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).pan,
            0.5,
            "the split cell pan is stored"
        );
    }

    #[test]
    fn a_mono_input_cell_writes_one_channel() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        let mut backend = CoreBackend::new(device);
        let pair = wire_pair(backend.device(), 2);
        let key = cell_key(0, 2, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        assert!(backend
            .device()
            .volume(ChannelId::Input(0), pair)
            .unwrap()
            > 0.0);
        assert_eq!(
            backend
                .device()
                .volume(ChannelId::Input(1), pair)
                .unwrap(),
            0.0
        );
    }

    #[test]
    fn a_linked_output_cell_writes_the_pair_send() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let block = wire_block(backend.device(), 2);
        let key = cell_key(0, 2, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let level = backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .expect("pair send is routed");
        assert!((level - db_to_linear(-6.0)).abs() < 0.001);
    }

    #[test]
    fn a_split_output_cell_writes_one_block() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let pair = wire_pair(&device, 4);
        device
            .set_output_linked(pair, false)
            .expect("split the destination pair");
        let mut backend = CoreBackend::new(device);
        let block = wire_block(backend.device(), 4);
        let key = cell_key(0, 4, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .is_some());
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block + 1)
            .is_none());
    }

    #[test]
    fn the_input_mix_record_pair_maps_through_the_display_order() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        assert_eq!(backend.input_mix_destination(0), 8, "Phones is display pair 3");
        assert_eq!(backend.input_mix_destination(1), 2, "AN 1/2 is display pair 0");
        assert_eq!(backend.input_mix_destination(8), 18, "ADAT 7/8 is display pair 8");
    }

    #[test]
    fn the_input_mix_comparator_round_trips_a_split_source_through_trim() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split the input pair");
        device.inputs_mut()[0].trim = -6.0;
        let mut backend = CoreBackend::new(device);
        // Internal pair 1 is AN 1/2; display position 0 is wire destination 2.
        backend.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-6.0)),
            (cell_key(0, 2, 1, 0), f32_value(0.5)),
        ]);
        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-120));
        words.insert(0x12a1, 50);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");

        // No-Trim keeps the untrimmed send level.
        backend
            .device_mut()
            .set_no_trim(2, true)
            .expect("exclude the destination from trim");
        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-60));
        words.insert(0x12a1, 50);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn the_input_mix_comparator_solves_a_linked_pair_balance() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::fireface::UcxDump;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // AN 1/2 is a linked source and a linked destination.
        backend.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-6.0)),
            (cell_key(1, 2, 0, 0), f32_value(-6.0)),
            (cell_key(0, 2, 1, 0), f32_value(-0.5)),
        ]);
        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-60));
        words.insert(0x12a1, 0);
        words.insert(0x12a2, ucx::fader_level(-120));
        words.insert(0x12a3, 0);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");

        // The unit's two records put the balance on the other side.
        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-120));
        words.insert(0x12a1, 0);
        words.insert(0x12a2, ucx::fader_level(-60));
        words.insert(0x12a3, 0);
        let dump = UcxDump::new(words);
        assert!(backend.adopt_input_mix(&dump) > 0);
        for source in [0, 1] {
            let cell = backend.cell(serialize::BLOCK_SOURCE_INPUT, source, 2);
            assert!(
                (cell.level - -6.0).abs() < 0.01,
                "source {source} level {}",
                cell.level
            );
            assert!(
                (cell.pan - 0.5).abs() < 0.007,
                "source {source} pan {}",
                cell.pan
            );
        }
    }

    #[test]
    fn a_linked_source_into_a_split_destination_adopts_the_display_offset() {
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, true)
            .expect("join the input pair");
        device
            .set_output_linked(1, false)
            .expect("split the AN 1/2 destination pair");
        let mut backend = CoreBackend::new(device);
        // Captured on the UCX: the even record left side is -6 dB, the odd
        // record right side is -18 dB.  The served split-destination cell
        // carries the +6.02 dB display offset.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, 0.02, 0.25, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, 3, -11.98, -0.25, 0.0);
        let mut words = HashMap::new();
        words.insert(0x12a0, 0xfc4d);
        words.insert(0x12a1, 0x0076);
        words.insert(0x12a2, 0xd76f);
        words.insert(0x12a3, 0x004c);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");

        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -6.0, 0.25, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, 3, -18.0, -0.25, 0.0);
        let items = backend.input_mix_differences(&dump);
        assert_eq!(items.len(), 2, "{items:?}");
        backend.adopt_input_mix(&dump);
        let even = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2);
        let odd = backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 3);
        assert!(
            (even.level - 0.02).abs() < 0.02,
            "the +6.02 dB display offset is restored, got {}",
            even.level
        );
        assert!(
            (odd.level - -11.98).abs() < 0.02,
            "the odd side display offset is restored, got {}",
            odd.level
        );
        assert_eq!(even.pan, 0.25, "a split destination keeps its stored pan");
        assert_eq!(odd.pan, -0.25, "a split destination keeps its stored pan");
    }

    #[test]
    fn an_off_split_record_matches_an_off_linked_source_cell() {
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(2, true)
            .expect("join the AN5/6 pair");
        device
            .set_output_linked(0, false)
            .expect("split the Phones pair");
        let mut backend = CoreBackend::new(device);
        // Phones is internal pair 0; display destinations 8 (left) and 9 (right).
        // One side cell is materialised off, the other is absent.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 4, 8, -293.98, 0.0, 0.0);
        backend
            .cells
            .remove(&(serialize::BLOCK_SOURCE_INPUT, 5, 9));
        // Split records (inputs 4 and 5 in block 0x18) with both sides at the
        // -650 tenths off encoding: level word 0xd76d, pan word 0x0076.
        let mut words = HashMap::new();
        for base in [0x18a8u16, 0x18aau16] {
            words.insert(base, 0xd76d);
            words.insert(base + 1, 0x0076);
        }
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.is_empty(),
            "off split records and off cells agree: {items:?}"
        );

        backend.adopt_input_mix(&dump);
        let left = backend.cell(serialize::BLOCK_SOURCE_INPUT, 4, 8);
        let right = backend.cell(serialize::BLOCK_SOURCE_INPUT, 5, 9);
        assert!(
            (left.level - -293.98).abs() < 0.01,
            "left off cell adopts the split off value, got {}",
            left.level
        );
        assert!(
            (right.level - -293.98).abs() < 0.01,
            "right off cell adopts the split off value, got {}",
            right.level
        );

        // A live host cell against the off record is still a difference.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 4, 8, 0.02, 0.0, 0.0);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.iter().any(|item| item
                .contains("AN5 -> Phones 7/8 left side: device -293.98 dB")),
            "{items:?}"
        );
    }

    #[test]
    fn an_off_split_record_matches_an_off_split_source_cell() {
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split the AN1/2 pair");
        device
            .set_output_linked(1, false)
            .expect("split the AN 1/2 pair");
        let mut backend = CoreBackend::new(device);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -300.0, 0.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 3, -300.0, 0.0, 0.0);
        let mut words = HashMap::new();
        words.insert(0x12a0, 0xd76d);
        words.insert(0x12a1, 0x0076);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.is_empty(),
            "off split record and off cells agree: {items:?}"
        );

        backend.adopt_input_mix(&dump);
        let left = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2);
        let right = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 3);
        assert_eq!(left.level, -300.0, "left off cell keeps the off sentinel");
        assert_eq!(right.level, -300.0, "right off cell keeps the off sentinel");
    }

    #[test]
    fn a_missing_host_cell_is_off_not_zero_db() {
        use totalcontrol_core::fireface::UcxDump;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .cells
            .remove(&(serialize::BLOCK_SOURCE_INPUT, 0, 2));
        let mut words = HashMap::new();
        words.insert(0x3d00, 0);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.is_empty(),
            "an absent host cell and an absent record are both off: {items:?}"
        );

        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-60));
        words.insert(0x12a1, 0);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.iter().any(|item| item.contains("AN1 -> AN 1/2 send")),
            "an absent host cell must differ from a live record: {items:?}"
        );
        backend.adopt_input_mix(&dump);
        let cell = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2);
        assert!(
            (cell.level - -6.0).abs() < 0.01,
            "the absent cell adopts the live record, got {}",
            cell.level
        );
    }

    #[test]
    #[ignore = "needs one Fireface UCX; writes and restores the unit scene"]
    fn ucx_split_input_mix_hardware_round_trip() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        use totalcontrol_core::fireface::{Fireface, Model};
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let units: Vec<_> = Fireface::enumerate()
            .into_iter()
            .filter(|info| info.model == Model::Ucx)
            .collect();
        assert_eq!(units.len(), 1, "exactly one UCX must be connected");
        let found = units.into_iter().next().unwrap();
        let mut device = Fireface::open_identity(&found.identity()).expect("open UCX");
        let backup = device.capture_scene();
        let mut backend = CoreBackend::new(device);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let dest = backend.input_mix_destination(1);
            backend
                .device_mut()
                .set_output_linked(1, false)
                .expect("split AN 1/2");
            backend
                .device_mut()
                .set_input_pair_linked(0, false)
                .expect("split input pair 0");
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest, -12.0, 0.25, 0.0);
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest + 1, -18.0, -0.25, 0.0);
            let previous = backend.begin_action();
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest, 0, -12.0);
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest, 1, 0.25);
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest + 1, 0, -18.0);
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest + 1, 1, -0.25);
            assert_eq!(backend.finish_action(previous), WriteOutcome::Acked);
            backend.device_mut().flush_control_writes().expect("flush");
            backend
                .device_mut()
                .capture_state_dump(Duration::from_secs(4))
                .expect("dump");
            let dump = UcxDump::new(backend.device().state_words().clone());
            let items = backend.input_mix_differences(&dump);
            assert!(items.is_empty(), "split source: {items:?}");

            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest, -6.0, 0.25, 0.0);
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest + 1, -30.0, -0.25, 0.0);
            assert!(!backend.input_mix_differences(&dump).is_empty());
            backend.adopt_input_mix(&dump);
            assert!((backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, dest).level - -12.0).abs() < 0.1);
            assert!((backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, dest + 1).level - -18.0).abs() < 0.1);

            backend
                .device_mut()
                .set_input_pair_linked(0, true)
                .expect("join input pair 0");
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest, 0.02, 0.25, 0.0);
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, dest + 1, -11.98, -0.25, 0.0);
            let previous = backend.begin_action();
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest, 0, 0.02);
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 1, dest + 1, 0, -11.98);
            assert_eq!(backend.finish_action(previous), WriteOutcome::Acked);
            backend.device_mut().flush_control_writes().expect("flush");
            backend
                .device_mut()
                .capture_state_dump(Duration::from_secs(4))
                .expect("dump");
            let dump = UcxDump::new(backend.device().state_words().clone());
            let items = backend.input_mix_differences(&dump);
            assert!(items.is_empty(), "linked source: {items:?}");

            // Off sends at the split destination: both side cells off, the
            // stored records at the off encoding, and no difference reported.
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, dest, -293.98, 0.25, 0.0);
            backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, dest + 1, -293.98, -0.25, 0.0);
            let previous = backend.begin_action();
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, dest, 0, -293.98);
            backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 1, dest + 1, 0, -293.98);
            assert_eq!(backend.finish_action(previous), WriteOutcome::Acked);
            backend.device_mut().flush_control_writes().expect("flush");
            backend
                .device_mut()
                .capture_state_dump(Duration::from_secs(4))
                .expect("dump");
            let dump = UcxDump::new(backend.device().state_words().clone());
            let items = backend.input_mix_differences(&dump);
            assert!(items.is_empty(), "linked source off: {items:?}");
        }));
        backend
            .device_mut()
            .apply_scene(&backup)
            .expect("restore scene");
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn a_split_source_at_a_split_destination_adopts_both_sides() {
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        device
            .set_output_linked(1, false)
            .expect("split AN 1/2 destination");
        let mut backend = CoreBackend::new(device);
        // Captured on the UCX: left -12 dB, right -18 dB.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -12.0, 0.25, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 3, -18.0, -0.25, 0.0);
        let mut words = HashMap::new();
        words.insert(0x12a0, 0xf88f);
        words.insert(0x12a1, 0x004c);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");

        // Perturb the host sides and adopt the unit record back.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -6.0, 0.25, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 3, -30.0, -0.25, 0.0);
        let items = backend.input_mix_differences(&dump);
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(backend.adopt_input_mix(&dump) >= 2);
        let left = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2);
        let right = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 3);
        assert!((left.level - -12.0).abs() < 0.01, "left {}", left.level);
        assert!((right.level - -18.0).abs() < 0.01, "right {}", right.level);
        assert_eq!(left.pan, 0.25, "the split pan stays stored");
        assert_eq!(right.pan, -0.25, "the split pan stays stored");
    }

    #[test]
    fn a_missing_input_mix_record_is_off_not_zero_db() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::fireface::UcxDump;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(0.0))]);
        let mut words = HashMap::new();
        // A dump without the send record still compares; absent is off.
        words.insert(0x3d00, 0);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(
            items.iter().any(|item| item.contains("AN1 -> AN 1/2 send")),
            "{items:?}"
        );
        backend.adopt_input_mix(&dump);
        assert!(
            backend
                .cell(serialize::BLOCK_SOURCE_INPUT, 0, 2)
                .level
                <= -65.0
        );
    }

    #[test]
    fn a_muted_input_is_not_compared_or_adopted() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        backend
            .device_mut()
            .set_mute(ChannelId::Input(0), true)
            .expect("mute the input");
        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-650));
        words.insert(0x12a1, 0);
        let dump = UcxDump::new(words);
        let items = backend.input_mix_differences(&dump);
        assert!(items.is_empty(), "{items:?}");
        backend.adopt_input_mix(&dump);
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).level,
            -6.0,
            "the stored send is retained while the source is muted"
        );
    }

    #[test]
    fn a_typed_load_settles_monitor_assignments_before_the_link_pass() {
        use totalcontrol_core::RmeDevice as _;

        // The saved state assigns Main Out to internal pair 1 and leaves
        // every Phones slot unassigned, so pair 0 (Phones 7/8) is split.
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        {
            let settings = source.device_mut().settings_mut();
            settings.main_out = Some(1);
            settings.main_b_out = Some(2);
            settings.phones_out = None;
            settings.phones_2_out = None;
            settings.phones_3_out = None;
            settings.phones_4_out = None;
        }
        source
            .device_mut()
            .set_output_linked(0, false)
            .expect("split the Phones pair");
        source
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join the input pair");
        source.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 8, -6.0, 0.0, 0.0);
        source.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, 9, -18.0, 0.0, 0.0);
        let state = source.persist_live_state();

        // The restoring backend opens with no Main Out assignment, so the
        // factory fallback would judge pair 0 a Monitor path and refuse
        // the saved split. The document assignments must win.
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        {
            let settings = restored.device_mut().settings_mut();
            settings.main_out = None;
            settings.main_b_out = None;
            settings.phones_out = None;
            settings.phones_2_out = None;
            settings.phones_3_out = None;
            settings.phones_4_out = None;
        }
        restored
            .device_mut()
            .set_output_linked(0, true)
            .expect("start linked");
        restored.load_live_state(&state).expect("load");
        assert_eq!(restored.load_failure(), None);
        assert!(
            !restored.device().output_linked(0),
            "the saved Phones split survives the load"
        );
        assert_eq!(restored.device().settings().main_out, Some(1));
    }

    #[test]
    fn a_typed_load_mirrors_the_hidden_side_of_a_linked_source() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        source.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        let mut document: serde_json::Value =
            serde_json::from_slice(&source.persist_live_state()).expect("document");
        for cell in document["host"]["cells"].as_array_mut().into_iter().flatten() {
            if cell["block"] == 0 && cell["source"] == 1 && cell["destination"] == 2 {
                cell["level"] = serde_json::json!(-300.0);
                cell["materialised"] = serde_json::json!(false);
            }
        }
        let document = serde_json::to_vec(&document).expect("serialize");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&document).expect("load");
        assert_eq!(
            restored.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2).level,
            -6.0,
            "the hidden side follows the linked source fader"
        );
    }

    #[test]
    fn clear_all_submixes_resets_the_matrix() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let block = wire_block(backend.device(), 2);
        let cell = cell_key(0, 2, 0, 0);
        backend.apply(&[(cell, f32_value(-6.0))]);
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .is_some());

        let reset = [0x05, 0x00, 0x00, 0xd0];
        let changed = backend.apply(&[(reset, f32_value(1000.0))]);
        // The selector is an action, not a state record.
        assert!(!changed.iter().any(|(key, _)| *key == reset));
        // The reset result reaches the client as ordinary cell records.
        assert!(changed
            .iter()
            .any(|(key, value)| *key == cell && crate::record::value_f32(value) <= -300.0));
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .is_none());
        let after: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            after[&crate::state_map::cell_key(0, 0, 0, 0)],
            f32_value(-65.0)
        );
    }

    /// Differential check against a captured TotalMix FX state.  Run with
    /// `TOTALMIX_STATE_BLOB=<path>`; the capture is never committed.  Every
    /// matrix cell in the capture must survive load and re-serialization
    /// unchanged, which proves the served matrix equals the host's matrix.
    #[test]
    #[ignore = "needs a captured state blob in TOTALMIX_STATE_BLOB"]
    fn a_captured_state_round_trips_its_matrix() {
        use crate::record::value_f32;
        let path = std::env::var("TOTALMIX_STATE_BLOB").expect("TOTALMIX_STATE_BLOB");
        let blob = std::fs::read(path).expect("read capture");
        let records = decode_records(&blob);
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.load_state(&records);

        let cells = |records: &[([u8; 4], [u8; 4])]| {
            records
                .iter()
                .filter(|(key, _)| matches!(key[3] & 0x7f, 0x40 | 0x41))
                .filter(|(key, _)| key[2] < 18)
                .map(|(key, value)| (*key, *value))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = cells(&records);
        let after = cells(&decode_records(&backend.blob()));
        let mut differences = 0;
        for (key, value) in &before {
            match after.get(key) {
                Some(served) if served == value => {}
                Some(served) => {
                    differences += 1;
                    if differences <= 20 {
                        eprintln!(
                            "value {}: host {:.3}, td {:.3}",
                            key.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                            value_f32(value),
                            value_f32(served)
                        );
                    }
                }
                None => {
                    differences += 1;
                    if differences <= 20 {
                        eprintln!(
                            "missing {}",
                            key.iter().map(|b| format!("{b:02x}")).collect::<String>()
                        );
                    }
                }
            }
        }
        for key in after.keys() {
            if !before.contains_key(key) {
                differences += 1;
                if differences <= 20 {
                    eprintln!(
                        "extra {}",
                        key.iter().map(|b| format!("{b:02x}")).collect::<String>()
                    );
                }
            }
        }
        assert_eq!(differences, 0, "matrix differs from the captured host");
    }

    /// Compare one link action against a captured host pair.  Run with
    /// `TOTALMIX_SPLIT_BEFORE` and `TOTALMIX_SPLIT_AFTER` set to the state
    /// before and after the host action; the captures are never committed.
    #[test]
    #[ignore = "needs captured host states in TOTALMIX_SPLIT_BEFORE/AFTER"]
    fn a_captured_link_action_matches_the_host() {
        use crate::record::value_f32;
        use crate::state_map::{cell_key, channel_key};
        let before_path = std::env::var("TOTALMIX_SPLIT_BEFORE").expect("before capture");
        let after_path = std::env::var("TOTALMIX_SPLIT_AFTER").expect("after capture");
        let block: u8 = std::env::var("TOTALMIX_SPLIT_BLOCK")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(2);
        let pair: usize = std::env::var("TOTALMIX_SPLIT_PAIR")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let value: f32 = std::env::var("TOTALMIX_SPLIT_VALUE")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.0);
        let before = std::fs::read(before_path).expect("read before");
        let after = std::fs::read(after_path).expect("read after");
        let records = decode_records(&before);
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.load_state(&records);
        let key = match std::env::var("TOTALMIX_SPLIT_CELL") {
            Ok(spec) => {
                let parts: Vec<usize> = spec
                    .split(',')
                    .filter_map(|part| part.trim().parse().ok())
                    .collect();
                assert_eq!(parts.len(), 4, "TOTALMIX_SPLIT_CELL src,dest,field,block");
                cell_key(parts[0] as u8, parts[1] as u8, parts[2] as u8, parts[3] as u8)
            }
            Err(_) => channel_key(block, (pair * 2) as u8, 0x0000, 0),
        };
        backend.apply(&[(key, crate::record::f32_value(value))]);

        let cells = |records: &[([u8; 4], [u8; 4])]| {
            records
                .iter()
                .filter(|(key, _)| matches!(key[3] & 0x7f, 0x40 | 0x41))
                .filter(|(key, _)| key[2] < 18)
                .map(|(key, value)| (*key, *value))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let wanted = cells(&decode_records(&after));
        let served = cells(&decode_records(&backend.blob()));
        let mut differences = 0;
        for (key, value) in &wanted {
            match served.get(key) {
                Some(actual) if actual == value => {}
                Some(actual) => {
                    let tolerance = if key[0] == 0 { 0.02 } else { 0.011 };
                    if (value_f32(value) - value_f32(actual)).abs() <= tolerance {
                        continue;
                    }
                    differences += 1;
                    if differences <= 40 {
                        eprintln!(
                            "value {}: host {:.3} {}, td {:.3} {}",
                            key.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                            value_f32(value),
                            value.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                            value_f32(actual),
                            actual
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>()
                        );
                    }
                }
                None => {
                    differences += 1;
                    if differences <= 40 {
                        eprintln!(
                            "missing {}",
                            key.iter().map(|b| format!("{b:02x}")).collect::<String>()
                        );
                    }
                }
            }
        }
        for key in served.keys() {
            if !wanted.contains_key(key) {
                differences += 1;
                if differences <= 40 {
                    eprintln!(
                        "extra {}",
                        key.iter().map(|b| format!("{b:02x}")).collect::<String>()
                    );
                }
            }
        }
        assert_eq!(differences, 0, "link action differs from the host");
    }

    #[test]
    fn the_main_bus_has_the_factory_defaults() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&cell_key(0, 0, 0, 0)], f32_value(-65.0));
        assert_eq!(blob[&cell_key(0, 0, 0, 1)], f32_value(0.0));
        assert_eq!(blob[&cell_key(0, 0, 1, 0)], f32_value(0.0));
        assert_eq!(blob[&cell_key(0, 0, 2, 0)], f32_value(0.0));
    }

    /// Hardware loopback check for the Main bus.  Configure the internal
    /// loopback first (`fireface-hwdep loopback-setup AN5/6 pb1`) and run the
    /// pattern probe before and after.
    #[cfg(feature = "alsa")]
    #[test]
    #[ignore = "hardware: needs the Fireface and the internal loopback"]
    fn hardware_main_cell_reaches_the_assigned_pair() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = Device::open_model("fireface", None)
            .expect("open device")
            .backend();
        // Assign AN5/6 (display channel 4 on the UCX) as Main Out.
        backend.apply(&[([0x11, 0x00, 0x00, 0xb0], f32_value(4.0))]);
        // Main bus, playback pair 0.  `MAIN_LEVEL_DB` selects the level so a
        // 0 dB and a -6 dB run can be compared through the same path.
        let level = std::env::var("MAIN_LEVEL_DB")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-6.0);
        backend.apply(&[(cell_key(0, 0, 0, 1), f32_value(level))]);
    }

    #[test]
    fn a_state_load_applies_the_saved_pans_after_the_split() {
        use crate::record::f32_value;
        use crate::state_map::{cell_key, channel_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The pan records come first in the file; the split record follows.
        // The saved pans must still win.
        let records = vec![
            (cell_key(0, 2, 1, 0), f32_value(0.0)),
            (cell_key(0, 4, 1, 0), f32_value(0.0)),
            (channel_key(0, 0, 0x0000, 0), f32_value(0.0)),
        ];
        backend.load_state(&records);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&cell_key(0, 2, 1, 0)], f32_value(0.0));
        assert_eq!(blob[&cell_key(0, 4, 1, 0)], f32_value(0.0));
    }

    #[test]
    fn a_state_load_keeps_both_split_output_fader_balances() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, fader_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The fader records come first; the split record follows.  A split
        // transition must not overwrite the saved odd fader with the even
        // value.
        let records = vec![
            (fader_key(2, 1), f32_value(0.5)),
            (fader_key(3, 1), f32_value(-0.5)),
            (fader_key(2, 0), f32_value(-20.0)),
            (fader_key(3, 0), f32_value(-10.0)),
            (channel_key(2, 2, 0x0000, 0), f32_value(0.0)),
        ];
        backend.load_state(&records);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!((value_f32(&blob[&fader_key(2, 1)]) - 0.5).abs() < 0.02);
        assert!((value_f32(&blob[&fader_key(3, 1)]) + 0.5).abs() < 0.02);
        assert!((value_f32(&blob[&fader_key(2, 0)]) + 20.0).abs() < 0.05);
        assert!((value_f32(&blob[&fader_key(3, 0)]) + 10.0).abs() < 0.05);
        assert_eq!(value_f32(&blob[&channel_key(2, 2, 0x0000, 0)]), 0.0);
    }

    #[test]
    fn a_hardware_send_updates_main_without_a_delta_or_a_poll_echo() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes(); // seed the poll baseline
        let main = cell_key(0, 0, 0, 0);
        let changed = backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-22.6))]);
        assert!(!changed.iter().any(|(key, _)| *key == main));
        assert!((backend.main_cell(0, 0, 0) + 22.6).abs() < 0.01);
        let polled = backend.poll_changes();
        assert!(!polled.iter().any(|(key, _)| *key == main));
    }

    #[test]
    fn a_split_write_to_a_monitor_pair_is_refused() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let internal_pair = (0..backend.device().output_pair_count())
            .find(|&pair| backend.is_monitor_output_pair(pair))
            .expect("a monitor pair exists");
        backend.device_mut().set_output_linked(internal_pair, true).unwrap();
        let display_pair = crate::core_backend::internal_to_display(
            &backend.device().output_display_order(),
            internal_pair,
        );
        let key = channel_key(2, (display_pair * 2) as u8, 0x0000, 0);
        let _ = backend.apply(&[(key, f32_value(0.0))]);
        assert!(
            backend.device().output_linked(internal_pair),
            "monitor pair {internal_pair} must stay linked"
        );
        let blob: std::collections::HashMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&blob[&key]), 1.0, "served link stays joined");
    }

    #[test]
    fn a_polled_device_split_of_a_monitor_pair_relinks() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = (0..backend.device().output_pair_count())
            .find(|&pair| backend.is_monitor_output_pair(pair))
            .expect("a monitor pair exists");
        backend.device_mut().set_output_linked(pair, false).unwrap();
        assert!(!backend.device().output_linked(pair));
        let _ = backend.poll_changes();
        assert!(
            backend.device().output_linked(pair),
            "monitor pair {pair} must be re-linked by the poll"
        );
    }

    #[test]
    fn an_even_parity_key_is_ignored() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-20.0))]);
        let odd = cell_key(0, 0, 0, 0);
        let even = [0x00, 0x00, 0x00, 0xc0];
        assert!(key_has_odd_parity(&odd));
        assert!(!key_has_odd_parity(&even));

        let changed = backend.apply(&[(even, f32_value(-6.0))]);
        assert!(changed.is_empty());
        assert_eq!(backend.main_cell(0, 0, 0), -20.0);

        let changed = backend.apply(&[(odd, f32_value(-6.0))]);
        assert!(changed
            .iter()
            .any(|(key, value)| *key == odd && *value == f32_value(-6.0)));
        assert_eq!(backend.main_cell(0, 0, 0), -6.0);
    }

    #[test]
    fn the_served_main_display_is_the_model_cell() {
        use crate::record::f32_value;
        use crate::state_map::{cell_key, channel_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let main = cell_key(0, 0, 0, 0);
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let key = (Source::Channel(id), Destination::Main);

        backend.apply(&[(cell_key(0, 0, 2, 0), f32_value(-6.0))]);
        let served = served_records(&backend.blob());
        let cell = backend.state.cells.get(&key).expect("model Main cell");
        assert_eq!(
            cell.level.value,
            Value::Number(crate::record::value_f32(&served[&main]))
        );
        assert_eq!(cell.level.meta.authority, Authority::Derived);
        assert_eq!(cell.level.meta.sync, Sync::InSync);

        backend.apply(&[(channel_key(0, 0, 0x0000, 0), f32_value(0.0))]);
        let served = served_records(&backend.blob());
        let cell = backend.state.cells.get(&key).expect("model Main cell");
        assert_eq!(
            cell.level.value,
            Value::Number(crate::record::value_f32(&served[&main]))
        );
        assert_eq!(
            cell.pan.value,
            Value::Number(crate::record::value_f32(&served[&cell_key(0, 0, 1, 0)]))
        );
    }

    #[test]
    fn a_main_cell_delta_reaches_every_routed_pair() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_volume(ChannelId::Input(0), 0, db_to_linear(-20.0))
            .expect("route pair 0");
        device
            .set_volume(ChannelId::Input(0), 1, db_to_linear(-30.0))
            .expect("route pair 1");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);
        backend.set_main_cell(0, 0, 0, -20.0);
        let main = cell_key(0, 0, 0, 0);
        backend.apply(&[(main, f32_value(-10.0))]);

        let pair0 = backend.device().volume(ChannelId::Input(0), 0).unwrap();
        let pair1 = backend.device().volume(ChannelId::Input(0), 1).unwrap();
        assert!((serialize::linear_to_db(pair0) - (-10.0)).abs() < 0.01);
        assert!((serialize::linear_to_db(pair1) - (-20.0)).abs() < 0.01);
    }

    #[test]
    fn a_linked_pair_mirrors_a_mute_written_on_the_hidden_member() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Total Reset leaves input 0/1 split.  Join the pair, then mute the
        // hidden odd member.  The host mirrors the write to the even member.
        backend.apply(&[(channel_key(0, 0, 0x0000, 0), f32_value(1.0))]);
        assert!(
            backend.device().input_pair_linked(0),
            "input pair 0 joined"
        );
        backend.apply(&[(channel_key(0, 1, 0x0002, 0), f32_value(1.0))]);
        let linked: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            crate::record::value_f32(&linked[&channel_key(0, 0, 0x0002, 0)]),
            1.0,
            "the hidden member's mute mirrors to the served even member"
        );
        // Splitting the pair reveals the odd member's own strip; the mirror
        // wrote it too.
        backend.apply(&[(channel_key(0, 0, 0x0000, 0), f32_value(0.0))]);
        let split: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for channel in 0..2u8 {
            assert_eq!(
                crate::record::value_f32(&split[&channel_key(0, channel, 0x0002, 0)]),
                1.0,
                "input {channel} keeps the mirrored mute after a split"
            );
        }
    }

    #[test]
    fn a_split_destination_pan_moves_the_main_for_a_linked_source() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split output pair 0");
        // A linked source pair: the block pan is its own value, and the
        // Main display pan follows it.
        backend.apply(&[(cell_key(4, 2, 0, 0), f32_value(-6.0))]);
        backend.apply(&[(cell_key(4, 2, 1, 0), f32_value(0.5))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!((crate::record::value_f32(&blob[&cell_key(4, 2, 1, 0)]) - 0.5).abs() < 0.01);
        assert!((crate::record::value_f32(&blob[&cell_key(4, 2, 0, 0)]) + 6.0).abs() < 0.01);
        // A linked source pair follows its mono block pan: the Main display
        // pan takes the written value.
        assert!(
            (crate::record::value_f32(&blob[&cell_key(4, 0, 1, 0)]) - 0.5).abs() < 0.01,
            "linked source Main pan follows the cell pan"
        );
        // A mono source keeps its own pan on the cell and does not move
        // the Main display pan.
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        backend
            .device_mut()
            .set_pan(ChannelId::Input(0), 0, 0)
            .expect("centre");
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        backend.apply(&[(cell_key(0, 2, 1, 0), f32_value(-0.5))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!((crate::record::value_f32(&blob[&cell_key(0, 2, 1, 0)]) + 0.5).abs() < 0.01);
        assert!((crate::record::value_f32(&blob[&cell_key(0, 0, 1, 0)])).abs() < 0.01);
    }

    #[test]
    fn a_hardware_send_moves_the_main_only_as_the_reference() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut device = MockDevice::open_uc().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        device.set_pan(ChannelId::Input(0), 0, 0).expect("centre");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);
        let level = |backend: &CoreBackend<MockDevice>, dest: u8| {
            let blob: std::collections::BTreeMap<_, _> =
                decode_records(&backend.blob()).into_iter().collect();
            crate::record::value_f32(&blob[&cell_key(0, dest, 0, 0)])
        };
        let main = |backend: &CoreBackend<MockDevice>| level(backend, 0);

        // A first send from silence sets the fader.
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-12.0))]);
        assert!((main(&backend) + 12.0).abs() < 0.01);
        // The reference submix (display pair 0) moves it.
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        assert!((main(&backend) + 6.0).abs() < 0.01);
        // A later send to another pair does not.
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-20.0))]);
        assert!((main(&backend) + 6.0).abs() < 0.01);
        // A Main write shifts every routed send by the delta.
        backend.apply(&[(cell_key(0, 0, 0, 0), f32_value(-10.0))]);
        assert!((main(&backend) + 10.0).abs() < 0.01);
        assert!((level(&backend, 2) + 10.0).abs() < 0.01);
        assert!((level(&backend, 4) + 24.0).abs() < 0.01);
    }

    #[test]
    fn a_main_pan_write_shifts_the_sends_and_rederives_the_display() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_uc().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        device.set_pan(ChannelId::Input(0), 0, 0).expect("centre");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);

        // One routed send with pan 0.  The Main pan starts at 0.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -12.0, 0.0, 0.0);
        backend.recompute_main_source(serialize::BLOCK_SOURCE_INPUT, 0);
        assert!(backend.cell(0, 0, 4).pan.abs() < 0.01);
        assert!(backend.main_cell(0, 0, 1).abs() < 0.01);

        // With the display at 0.0, a write of 0.43 moves the send by +0.43.
        backend.apply(&[(cell_key(0, 0, 1, 0), f32_value(0.43))]);
        assert!((backend.cell(0, 0, 4).pan - 0.43).abs() < 0.01);
        assert!((backend.main_cell(0, 0, 1) - 0.43).abs() < 0.01);

        // With the display at 0.29 and the send at 0.0, a write of -0.21
        // moves the send by -0.5.  The display settles to the mean of the
        // shifted cells, which is -0.5 for this single send.
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -12.0, 0.0, 0.0);
        backend.set_main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 1, 0.29);
        backend.apply(&[(cell_key(0, 0, 1, 0), f32_value(-0.21))]);
        assert!((backend.cell(0, 0, 4).pan + 0.5).abs() < 0.01);
        assert!((backend.main_cell(0, 0, 1) + 0.5).abs() < 0.01);
    }

    #[test]
    fn a_main_write_leaves_the_hidden_odd_destination_cell() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        // Display pair 0 is internal pair 1; keep it linked.
        device
            .set_output_linked(1, true)
            .expect("link the display pair 0");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        let mut backend = CoreBackend::new(device);
        let input = serialize::BLOCK_SOURCE_INPUT;
        backend.set_cell(input, 0, 2, -12.0, 0.0, 0.0);
        backend.set_cell(input, 0, 3, -12.0, 0.5, 0.0);
        backend.recompute_main_source(input, 0);
        let odd_level = backend.cell(input, 0, 3).level;
        let odd_pan = backend.cell(input, 0, 3).pan;

        backend.apply(&[(cell_key(0, 0, 1, 0), f32_value(0.4))]);

        assert!((backend.cell(input, 0, 2).pan - 0.4).abs() < 0.01);
        assert_eq!(
            backend.cell(input, 0, 3).pan,
            odd_pan,
            "the hidden odd destination keeps its pan"
        );
        assert_eq!(
            backend.cell(input, 0, 3).level,
            odd_level,
            "the hidden odd destination keeps its level"
        );
    }

    #[test]
    fn a_quieter_reference_write_leaves_the_louder_send_on_the_main() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_uc().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        device.set_pan(ChannelId::Input(0), 0, 0).expect("centre");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);

        // A routed send on another pair sets the display to -12 dB.
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-12.0))]);
        assert!((backend.main_cell(0, 0, 0) + 12.0).abs() < 0.01);
        // A quieter write to the reference pair does not assign the display
        // value; `cell_helper_a` keeps the scan maximum.
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-20.0))]);
        assert!((backend.main_cell(0, 0, 0) + 12.0).abs() < 0.01);
        // A louder reference send does raise it.
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        assert!((backend.main_cell(0, 0, 0) + 6.0).abs() < 0.01);
    }

    #[test]
    fn an_output_join_derives_the_main_from_the_pre_fold_cells() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        backend
            .device_mut()
            .set_playback_linked(0, true)
            .expect("link playback pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 0, 2, 6.02, -1.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 0, 3, 6.02, 1.0, 0.0);
        backend.recompute_main_source(serialize::BLOCK_SOURCE_PLAYBACK, 0);
        assert!((backend.main_cell(1, 0, 0) - 6.02).abs() < 0.01);

        backend.normalise_output_pair(2, true);

        // The fold writes the pair value (0 dB) into the cell, but the Main
        // level stays the pre-fold value.
        assert!(backend.cell(1, 0, 2).level.abs() < 0.01);
        assert!(
            (backend.main_cell(1, 0, 0) - 6.02).abs() < 0.01,
            "main {}",
            backend.main_cell(1, 0, 0)
        );
    }

    #[test]
    fn an_output_join_of_a_split_source_derives_the_post_fold_main() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display pair 0 is internal pair 1.  Split it, and keep the pair at
        // destination 8 linked so the Main pan has a second contributor.
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        let order = backend.device().output_display_order();
        let linked_pair = order[3];
        backend
            .device_mut()
            .set_output_linked(linked_pair, true)
            .expect("link the destination-8 pair");
        backend
            .device_mut()
            .set_playback_linked(0, false)
            .expect("split playback pair 0");
        let playback = serialize::BLOCK_SOURCE_PLAYBACK;
        backend.set_cell(playback, 0, 2, 0.0, 0.4, 0.0);
        backend.set_cell(playback, 0, 3, 0.0, 0.6, 0.0);
        backend.set_cell(playback, 0, 8, 0.0, -1.0, 0.0);

        // The link write stores the joined leaf before the normalisation.
        backend
            .device_mut()
            .set_output_linked(1, true)
            .expect("link the display pair 0");
        backend.normalise_output_pair(2, true);

        // The split source pair folds first: two 0 dB rows with pans 0.4 and
        // 0.6 become +3.01 dB at pan 0.  Main is then derived from that
        // folded cell, so the level is +3.01 and the pan is the mean of 0 and
        // the linked pair's -1.
        assert!((backend.cell(1, 0, 2).level - 3.0103).abs() < 0.01);
        assert!(backend.cell(1, 0, 2).pan.abs() < 0.01);
        assert!(
            (backend.main_cell(1, 0, 0) - 3.0103).abs() < 0.01,
            "main level {}",
            backend.main_cell(1, 0, 0)
        );
        assert!(
            (backend.main_cell(1, 0, 1) + 0.5).abs() < 0.01,
            "main pan {}",
            backend.main_cell(1, 0, 1)
        );
    }

    #[test]
    fn an_output_split_of_a_linked_source_derives_the_pre_rewrite_main() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display pair 0 is internal pair 1.  Keep it linked for the start
        // state, then split it.
        backend
            .device_mut()
            .set_output_linked(1, true)
            .expect("link the display pair 0");
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("link input pair 0");
        let order = backend.device().output_display_order();
        let linked_pair = order[3];
        backend
            .device_mut()
            .set_output_linked(linked_pair, true)
            .expect("link the destination-8 pair");
        let input = serialize::BLOCK_SOURCE_INPUT;
        backend.set_cell(input, 0, 2, 6.02, 0.0, 0.0);
        backend.set_cell(input, 0, 8, 0.0, 1.0, 0.0);
        // A stale Main value that is not the scan of the current cells.
        backend.set_main_cell(input, 0, 0, 0.5);
        backend.set_main_cell(input, 0, 1, -0.9);

        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        backend.normalise_output_pair(2, false);

        // A linked source pair publishes Main before the rewrite: level 6.02
        // from the pre-split destination-2 cells, then the split writes
        // 12.04 into them.  The pan is the mean of destination 2 (0) and the
        // linked destination-8 pan (1.0).
        assert!(
            (backend.main_cell(input, 0, 0) - 6.02).abs() < 0.01,
            "main level {}",
            backend.main_cell(input, 0, 0)
        );
        assert!(
            (backend.main_cell(input, 0, 1) - 0.5).abs() < 0.01,
            "main pan {}",
            backend.main_cell(input, 0, 1)
        );
        assert!((backend.cell(input, 0, 2).level - 12.04).abs() < 0.01);
    }

    #[test]
    fn an_output_split_of_a_split_source_derives_the_post_rewrite_main() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(1, true)
            .expect("link the display pair 0");
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        let order = backend.device().output_display_order();
        let linked_pair = order[3];
        backend
            .device_mut()
            .set_output_linked(linked_pair, true)
            .expect("link the destination-8 pair");
        let input = serialize::BLOCK_SOURCE_INPUT;
        backend.set_cell(input, 0, 2, 0.0, 0.0, 0.0);
        backend.set_cell(input, 0, 8, -20.0, 0.0, 0.0);
        backend.set_main_cell(input, 0, 0, 0.5);
        backend.set_main_cell(input, 0, 1, -0.9);

        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        backend.normalise_output_pair(2, false);

        // A split source pair publishes Main after the rewrite.  The split
        // writes -3.01 dB into destination 2, which is louder than the
        // untouched destination-8 send at -20 dB, so Main becomes -3.01.
        assert!(
            (backend.main_cell(input, 0, 0) + 3.01).abs() < 0.01,
            "main level {}",
            backend.main_cell(input, 0, 0)
        );
        assert!((backend.cell(input, 0, 2).level + 3.01).abs() < 0.01);
    }

    #[test]
    fn an_output_split_keeps_the_main_display() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display pair 0 is internal pair 1.  Start linked so the split is a
        // real transition; the linked source pair gets the +6.02 cell offset.
        backend
            .device_mut()
            .set_output_linked(1, true)
            .expect("link the display pair 0");
        backend
            .device_mut()
            .set_playback_linked(0, true)
            .expect("link playback pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 0, 2, 0.0, 0.0, 0.0);
        backend.recompute_main_source(serialize::BLOCK_SOURCE_PLAYBACK, 0);
        assert!(backend.main_cell(1, 0, 0).abs() < 0.01);

        backend.normalise_output_pair(2, false);

        // The cells split (level + 6.02, hard pans), but the split path jumps
        // to the common exit without the `cell_helper_a` loop, so the Main
        // row keeps its previous value.
        assert!((backend.cell(1, 0, 2).level - 6.02).abs() < 0.01);
        assert!(backend.main_cell(1, 0, 0).abs() < 0.01);
        assert!(backend.main_cell(1, 0, 1).abs() < 0.01);
    }

    #[test]
    fn an_output_join_keeps_the_hidden_odd_row_for_a_later_split() {
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display pair 0 is internal pair 1 on the UCX.  Playback pair 0 is
        // split so the two destination rows carry independent pans.
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        backend
            .device_mut()
            .set_playback_linked(0, false)
            .expect("split playback pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 0, 2, -6.0, 0.3, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 0, 3, -6.0, 0.7, 0.0);

        // The join folds the even row and hides the odd row.  The stored odd
        // pan stays for the next split (`model_setter` group-2 join writes
        // only the even row).
        backend.normalise_output_pair(2, true);
        assert!((backend.cell(1, 0, 3).pan - 0.7).abs() < 0.001);
        assert!(!backend.cell(1, 0, 3).materialised);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(!blob.contains_key(&cell_key(0, 3, 1, 1)));

        // A later split serves the preserved value again.
        backend.normalise_output_pair(2, false);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let pan = crate::record::value_f32(&blob[&cell_key(0, 3, 1, 1)]);
        assert!((pan - 0.7).abs() < 0.001, "odd pan {pan}");
    }

    #[test]
    fn a_split_destination_right_write_keeps_the_pair_base_cell() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Output pair 0 is split.  Playback pair 5 (sources 10/11) is
        // linked and carries a loud send on the linked Phones pair, so the
        // Main display stays at +6.02 dB.
        // Display pair 0 is internal pair 1 on the UCX.
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split the display pair 0");
        backend
            .device_mut()
            .set_playback_linked(5, true)
            .expect("link playback pair 5");
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 10, 12, 6.02, 0.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_PLAYBACK, 10, 3, -293.98, 0.0, 0.0);
        backend.recompute_main_source(serialize::BLOCK_SOURCE_PLAYBACK, 10);

        backend.apply(&[(cell_key(10, 3, 0, 1), f32_value(-53.0))]);

        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let level = crate::record::value_f32(&blob[&cell_key(10, 3, 0, 1)]);
        assert!((level + 53.0).abs() < 0.01, "right cell {level}");
        // The odd source column is hidden; the pair base carries the value.
        assert!(!blob.contains_key(&cell_key(11, 3, 0, 1)));
        // The write does not assign the Main display.
        assert!((backend.main_cell(1, 10, 0) - 6.02).abs() < 0.01);
        assert!(backend.main_cell(1, 10, 1).abs() < 0.01);
    }

    #[test]
    fn a_later_send_raises_the_main_to_the_maximum() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let target = wire_pair(&device, 4);
        device
            .set_volume(ChannelId::Input(0), 0, db_to_linear(-20.0))
            .expect("route the other pair");
        device
            .set_volume(ChannelId::Input(0), target, db_to_linear(-30.0))
            .expect("route the target pair");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);
        backend.set_main_cell(0, 0, 0, -20.0);
        let cell = cell_key(0, 4, 0, 0);
        backend.apply(&[(cell, f32_value(-5.0))]);

        let pair0 = backend.device().volume(ChannelId::Input(0), 0).unwrap();
        let pair1 = backend
            .device()
            .volume(ChannelId::Input(0), target)
            .unwrap();
        assert!((serialize::linear_to_db(pair0) - (-20.0)).abs() < 0.01);
        assert!((serialize::linear_to_db(pair1) - (-5.0)).abs() < 0.01);
        // cell_helper_a recomputes the Main display as the maximum routed
        // level; the later, louder send raises it to -5 dB.
        assert!((backend.main_cell(0, 0, 0) - (-5.0)).abs() < 0.01);
    }

    /// Cross-model key check.  Run with `TOTALMIX_STATE_BLOB=<capture>` for
    /// any model: every captured cell must satisfy the key rule.
    #[test]
    #[ignore = "needs a captured state blob in TOTALMIX_STATE_BLOB"]
    fn every_captured_cell_obeys_the_key_rule() {
        let path = std::env::var("TOTALMIX_STATE_BLOB").expect("TOTALMIX_STATE_BLOB");
        let blob = std::fs::read(path).expect("read capture");
        let mut cells = 0;
        for (key, _) in decode_records(&blob) {
            let Some(source_block) = crate::state_map::cell_source_block(&key) else {
                continue;
            };
            cells += 1;
            let field = key[0];
            let dest = key[1];
            let src = key[2];
            let group = (key[3] >> 7) & 1;
            assert_eq!(
                group,
                crate::state_map::cell_group(src, dest, source_block, field),
                "key {}",
                key.iter().map(|b| format!("{b:02x}")).collect::<String>()
            );
        }
        assert!(cells > 0, "no mixer cells in the capture");
    }

    #[test]
    fn a_main_cell_reaches_the_assigned_pair() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);
        let key = cell_key(0, 0, 0, 1);
        backend.apply(&[(key, f32_value(-6.0))]);
        let gain = db_to_linear(-6.0);
        let blocks = backend.device().matrix_blocks_for_pair(0);
        for channel in [ChannelId::Playback(0), ChannelId::Playback(1)] {
            for block in blocks {
                let coefficient = backend
                    .device()
                    .main_coefficient(channel, block)
                    .expect("main coefficient written");
                assert!(
                    (coefficient - gain).abs() < 0.001,
                    "{channel:?} block {block}"
                );
            }
        }
    }

    #[test]
    fn assigning_main_reapplies_the_main_bus() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.settings_mut().main_out = Some(0);
        let mut backend = CoreBackend::new(device);
        backend.apply(&[(cell_key(0, 0, 0, 1), f32_value(-6.0))]);

        let assign = [0x11, 0x00, 0x00, 0xb0];
        backend.apply(&[(assign, f32_value(2.0))]);
        let main = backend.device().settings().main_out.expect("new main out");
        assert_eq!(main, display_to_internal(backend.device(), 2) / 2);
        let block = backend.device().matrix_blocks_for_pair(main)[0];
        let coefficient = backend
            .device()
            .main_coefficient(ChannelId::Playback(0), block)
            .expect("main coefficient on the new pair");
        assert!((coefficient - db_to_linear(-6.0)).abs() < 0.001);
    }

    #[test]
    fn a_cell_on_the_main_destination_stays_on_the_main_bus() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The Main cell is the displayed source fader: a write shifts the
        // routed sends, so the source needs one routing first.
        backend.apply(&[(cell_key(0, 4, 0, 0), f32_value(-20.0))]);
        let key = cell_key(0, 0, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&key], f32_value(-6.0));
        // The Main write does not create a cell on output pair 0.
        assert_eq!(blob[&cell_key(0, 2, 0, 0)], f32_value(-300.0));
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), 0)
            .is_none());
        // The routed send follows the Main delta.
        assert!((crate::record::value_f32(&blob[&cell_key(0, 4, 0, 0)]) + 6.0).abs() < 0.01);
    }

    #[test]
    fn a_main_cell_write_on_an_unrouted_source_is_a_no_op() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 0, 0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // A source with no routed send keeps the block default.
        assert_eq!(blob[&key], f32_value(-65.0));
    }

    #[test]
    fn total_reset_restores_input_status_defaults() {
        use crate::record::f32_value;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(reset, f32_value(5002.0))]);
        for input in backend.device().inputs() {
            assert_eq!(input.ref_level, 1);
            assert_eq!(input.fx_send_db, -300.0);
        }
    }

    #[test]
    fn a_split_serves_static_status_records_without_a_delta() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(reset, f32_value(5002.0))]);
        let split = channel_key(0, 8, 0, 0);
        let delta = backend.apply(&[(split, f32_value(0.0))]);
        assert!(
            !delta.iter().any(|(key, _)| is_static_status_record(key)),
            "a static status record never enters a delta"
        );
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // The full state carries the input status record and the group mask.
        assert!(blob.contains_key(&channel_key(0, 9, 0x0032, 0)));
        assert!(blob.contains_key(&channel_key(0, 9, 0x0033, 0)));
    }

    #[test]
    fn total_reset_restores_straight_playback_and_the_main_mix() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // Playback 0 is routed 1:1 to output pair 0 and mixed to Main.
        assert_eq!(blob[&cell_key(0, 2, 0, 1)], f32_value(0.0));
        assert_eq!(blob[&cell_key(0, 0, 0, 1)], f32_value(0.0));
        // The input cell from before the reset is gone.
        assert!(crate::record::value_f32(&blob[&cell_key(0, 2, 0, 0)]) <= -300.0);
    }

    #[test]
    fn a_total_reset_mixes_every_playback_into_a_linked_main_pair() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The seeded state supplies the Main Out assignment; a fresh mock has
        // none until the profile carries the factory default.
        backend.device_mut().settings_mut().main_out = Some(3);
        backend
            .device_mut()
            .set_output_linked(3, true)
            .expect("link the Main Out pair");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        let main = backend
            .device()
            .settings()
            .main_out
            .expect("the reset assigns a Main Out pair");
        assert!(
            backend.device().output_linked(main),
            "the UCX Main Out pair is linked"
        );
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let dest =
            (HARDWARE_DESTINATION_BASE + display_channel(backend.device(), main)) as u8;
        // Every playback pair base is routed to the Main Out pair at 0 dB,
        // not only the straight-playback pair.
        for source in (0..backend.device().playbacks().len()).step_by(2) {
            let key = cell_key(source as u8, dest, 0, 1);
            assert_eq!(
                blob[&key],
                f32_value(0.0),
                "playback {source} into the Main Out pair"
            );
        }
    }

    #[test]
    fn a_split_output_pair_hard_pans_linked_sources_only() {
        use crate::record::f32_value;
        use crate::state_map::{cell_key, channel_key};
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        // Keep the factory Main Out pair off the tested pair so the split is
        // not refused by the Monitor protection.
        backend.device_mut().settings_mut().main_out = Some(1);
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        backend
            .device_mut()
            .set_pan(ChannelId::Input(0), 0, 0)
            .expect("centre input 0");
        backend
            .device_mut()
            .set_pan(ChannelId::Input(1), 0, 0)
            .expect("centre input 1");
        let link = channel_key(2, 0, 0x0000, 0);
        backend.apply(&[(link, f32_value(0.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // A linked source pair is hard-panned into the two mono blocks and
        // carries the split off sentinel when it is unrouted.
        assert_eq!(blob[&cell_key(4, 2, 1, 0)], f32_value(-1.0));
        assert_eq!(blob[&cell_key(4, 3, 1, 0)], f32_value(1.0));
        assert_eq!(
            crate::record::value_f32(&blob[&cell_key(4, 2, 0, 0)]),
            crate::serialize::SPLIT_OFF_DB
        );
        // The mono analog inputs keep their centre pan and true silence.
        assert_eq!(blob[&cell_key(0, 2, 1, 0)], f32_value(0.0));
        assert_eq!(blob[&cell_key(0, 2, 0, 0)], f32_value(-300.0));
    }

    #[test]
    fn a_split_source_into_a_split_destination_uses_the_sine_fan_out() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split output pair 1");
        // The even destination row of output channel 2 is destination 4.
        let level = -20.0f32;
        let pan = 0.25f32;
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, level, pan, 0.0);
        backend.normalise_output_pair(2, false);
        let amp = 10f32.powf(0.05 * level);
        let even = 20.0 * (amp * ((1.0 - pan) * std::f32::consts::FRAC_PI_4).sin()).log10();
        let odd = 20.0 * (amp * ((pan + 1.0) * std::f32::consts::FRAC_PI_4).sin()).log10();
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(
            (value_f32(&blob[&cell_key(0, 4, 0, 0)]) - even).abs() < 0.05,
            "even got {} want {even}",
            value_f32(&blob[&cell_key(0, 4, 0, 0)])
        );
        assert!(
            (value_f32(&blob[&cell_key(0, 5, 0, 0)]) - odd).abs() < 0.05,
            "odd got {} want {odd}",
            value_f32(&blob[&cell_key(0, 5, 0, 0)])
        );
    }

    #[test]
    fn an_odd_output_link_write_rebuilds_cells_like_the_even_member() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split output pair 1");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -20.0, 0.25, 0.0);
        // No parity gate in the reference loops: an odd-member write on
        // output pair 1 (channel 3) rebuilds the destination pair's cells
        // exactly like the even member's write.
        backend.normalise_output_pair(3, false);
        let after = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4);
        assert!((after.level - -13.98).abs() < 0.01, "level {}", after.level);
        assert_eq!(after.pan, -1.0);
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 5).pan,
            1.0
        );
    }

    #[test]
    fn a_group_zero_split_uses_the_linear_clamp_not_the_sine() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, true)
            .expect("join output pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, 0.0, 0.0, 0.0);
        backend.normalise_source_pair(serialize::BLOCK_SOURCE_INPUT, 0, false);
        // pan 0 -> low = high = 1, so both sides are 0 dB.  The sine law
        // would give -3.01 dB.
        assert!((backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).level).abs() < 0.001);
        assert!((backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2).level).abs() < 0.001);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).pan, -1.0);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2).pan, 1.0);
    }

    #[test]
    fn the_cell_row_splits_store_mirror_main_and_reconcile() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join input pair 0");
        backend.law_violations = 0;
        assert!(backend.run_cell_laws(serialize::BLOCK_SOURCE_INPUT, 0, 2, 0, -12.0));
        assert_eq!(backend.law_violations, 0, "cell change set stays in the row");
        let even = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2);
        let odd = backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2);
        assert_eq!(even.level, -12.0);
        assert_eq!(odd.level, -12.0, "the mirror law copies the odd cell");
        assert!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0) > -300.0);
    }

    #[test]
    fn a_block3_global_runs_the_set_row() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.law_violations = 0;
        assert!(backend.write_monitor(0x001a, 1.0), "Dim is handled");
        assert_eq!(
            backend.state.monitor.global.fields[&FieldId::DimEnabled].value,
            Value::Bool(true)
        );
        assert!(backend.write_monitor(0x0027, 1.0), "Talkback is handled");
        assert_eq!(
            serialize::monitor_field(0x0027),
            Some(FieldId::TalkbackEnabled)
        );
        assert_eq!(
            backend.state.monitor.global.fields[&FieldId::TalkbackEnabled].value,
            Value::Bool(true)
        );
        let _ = backend.write_monitor(0x0028, 2.0);
        assert!(
            backend.device_mut().input_pair_linked(1),
            "a Talk source selection relinks its input pair"
        );
        assert_eq!(
            backend.law_violations, 0,
            "a block-3 global escapes the Set row: {:?}",
            backend.law_violation_details
        );
    }


    #[test]
    fn the_talk_and_listen_source_cells_follow_the_law() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.law_violations = 0;
        assert!(backend.write_monitor(0x0028, 0.0));
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).level, 0.0);
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0), 0.0);

        assert!(backend.write_monitor(0x0028, 2.0));
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).level,
            -300.0
        );
        assert_eq!(
            backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0),
            -65.0
        );
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 2, 2).level, 0.0);
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 2, 0), 0.0);

        assert!(backend.write_monitor(0x0029, 0.0));
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0), 0.0);
        let hardware = backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).level;
        assert!(backend.write_monitor(0x0029, 2.0));
        assert_eq!(
            backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0),
            -65.0
        );
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 2, 0), 0.0);
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).level,
            hardware,
            "the Listen source does not touch hardware cells"
        );
        assert_eq!(
            backend.law_violations, 0,
            "a source cell law escaped its row: {:?}",
            backend.law_violation_details
        );
    }


    #[test]
    fn every_migrated_family_validates_its_change_set() {
        use totalcontrol_core::fireface::UcxDump;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.law_violations = 0;

        let linked = backend.device().input_pair_linked(0);
        backend.write_link(serialize::BLOCK_SOURCE_INPUT, 0, !linked);
        backend.set_input_bool(0, FieldId::Mute, true);
        backend.set_input_number(0, FieldId::FxSend, -6.0);
        backend.set_playback_bool(0, FieldId::Mute, true);
        backend.set_playback_number(0, FieldId::FxSend, -6.0);
        backend.set_output_number(0, FieldId::OutputFaderLevel, -10.0);
        backend.set_output_bool(0, FieldId::Mute, true);
        backend.set_output_cue(0, true);
        backend.set_group_flag(crate::groups::GroupKind::Mute, 0, true);
        backend.set_group_members(
            crate::groups::GroupKind::Mute,
            0,
            [crate::mixer_model::ChannelId::new(
                crate::mixer_model::Family::Input,
                1,
                0,
            )]
            .into_iter()
            .collect(),
        );
        backend.apply(&[(
            serialize::block3_key(0x001a),
            crate::record::f32_value(1.0),
        )]);
        backend.apply(&[(
            serialize::block3_key(0x0011),
            crate::record::f32_value(0.0),
        )]);
        backend.apply(&[(
            serialize::block3_key(0x0019),
            crate::record::f32_value(0.0),
        )]);
        for (property, value) in [
            (0x0010u16, 1.0f32),
            (0x0017, 1.0),
            (0x001a, 1.0),
            (0x001b, -20.0),
            (0x001f, -10.0),
            (0x0020, 1.0),
            (0x0022, 1.0),
            (0x0023, 1.0),
            (0x0024, 1.0),
            (0x0025, 0.0),
            (0x0026, -6.0),
            (0x0027, 1.0),
            (0x0028, 0.0),
            (0x0029, 2.0),
            (0x002a, -20.0),
            (0x002b, -20.0),
            (0x0041, 1.0),
        ] {
            backend.apply(&[(
                serialize::block3_key(property),
                crate::record::f32_value(value),
            )]);
        }
        let words = std::collections::HashMap::new();
        backend.adopt_input_mix(&UcxDump::new(words));
        backend.load_state_with(&[], false);
        backend.reconfigure(&[]);
        backend.run_reset(5002.0);

        assert_eq!(
            backend.law_violations, 0,
            "a migrated transition changed an address outside its row: {:?}",
            backend.law_violation_details
        );
    }


    #[test]
    fn the_pair_mirror_copies_linked_source_cells_to_the_odd_member() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join input pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -12.0, 0.5, 3.0);
        backend.mirror_linked_source_cells();
        let odd = backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2);
        assert_eq!(odd.level, -12.0);
        assert_eq!(odd.pan, 0.5);
        assert_eq!(odd.flags, 3.0);
    }

    #[test]
    fn a_join_skips_the_talk_and_listen_input_pairs() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Start from the captured Total Reset state: input pairs 0 and 1 are
        // split, every other pair is linked.
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);
        backend.device_mut().settings_mut().talk_channel = Some(2); // pair 1
        backend.device_mut().settings_mut().listen_channel = Some(0); // pair 0
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5.0))]);
        assert!(!backend.device().input_pair_linked(0), "listen pair stays split");
        assert!(!backend.device().input_pair_linked(1), "talk pair stays split");
        assert!(backend.device().input_pair_linked(3), "other pairs join");
    }

    #[test]
    fn every_transition_kind_resolves_through_the_application_point() {
        for kind in TransitionKind::ALL {
            let order = compiled_law_order(*kind, Direction::Any, LawContext::ANY)
                .unwrap_or_else(|| panic!("{kind:?} has no compiled law row"));
            assert!(!order.is_empty(), "{kind:?} compiled to no laws");
        }
    }

    #[test]
    fn monitor_assignment_is_loaded_before_mutes_links_and_pans() {
        let monitor = crate::serialize::block3_key(0x0011);
        let mute = crate::state_map::channel_key(0, 0, 0x0002, 0);
        let link = crate::state_map::channel_key(0, 0, 0, 0);
        let pan = crate::state_map::cell_key(0, 4, 1, 0);
        let level = crate::state_map::cell_key(0, 4, 0, 0);
        assert!(is_mute_record(&mute));
        assert!(!is_mute_record(&link));
        assert!(load_rank(&monitor) < load_rank(&mute));
        assert!(load_rank(&mute) < load_rank(&link));
        assert!(load_rank(&link) < load_rank(&pan));
        assert!(load_rank(&pan) < load_rank(&level));
    }

    #[test]
    fn the_factory_main_out_pair_is_protected_without_an_assignment() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        {
            let settings = backend.device_mut().settings_mut();
            settings.main_out = None;
            settings.main_b_out = None;
            settings.phones_out = None;
            settings.phones_2_out = None;
            settings.phones_3_out = None;
            settings.phones_4_out = None;
        }
        let pair = backend
            .factory_monitor_output_pair()
            .expect("the UCX has a factory Main Out pair");
        assert!(
            backend.is_monitor_output_pair(pair),
            "the factory Main Out pair is a Monitor path"
        );
        assert!(
            !backend.is_monitor_output_pair(pair ^ 1),
            "the neighbour pair is not a Monitor path"
        );
    }

    #[test]
    fn a_muted_source_keeps_the_cell_without_a_device_send() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_mute(ChannelId::Input(0), true)
            .expect("mute input 0");
        let key = cell_key(0, 2, 0, 0);
        backend.apply(&[(key, f32_value(-12.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&blob[&key]),
            -12.0,
            "the stored send is retained while muted"
        );
        assert!(
            backend.device().matrix_cell(ChannelId::Input(0), 2).is_none(),
            "a muted source writes no device send"
        );
    }

    #[test]
    fn a_full_mixer_write_clears_an_absent_phones_cell() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let dest = backend.input_mix_destination(0);
        let internal = display_to_internal(backend.device(), (dest - HARDWARE_DESTINATION_BASE) & !1);
        let pair = internal / 2;
        assert_eq!(pair, 0, "display pair 0 is Phones on the UCX");
        backend
            .device_mut()
            .set_output_linked(pair, true)
            .expect("join Phones");
        backend
            .device_mut()
            .set_volume(ChannelId::Input(4), pair, 0.5)
            .expect("write a Phones send");
        assert!(
            backend
                .device()
                .volume(ChannelId::Input(4), pair)
                .expect("device send")
                > 0.1
        );

        backend.write_full_mixer();

        let actual = backend
            .device()
            .volume(ChannelId::Input(4), pair)
            .expect("device send");
        assert!(
            actual < 0.001,
            "an absent Phones cell is off and must be written off, got {actual}"
        );
    }

    #[test]
    fn a_full_mixer_write_clears_an_absent_cell() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let internal = display_to_internal(backend.device(), 0);
        let pair = internal / 2;
        backend
            .device_mut()
            .set_output_linked(pair, true)
            .expect("join the destination pair");
        backend
            .device_mut()
            .set_volume(ChannelId::Input(0), pair, 0.5)
            .expect("write a device send");
        assert!(
            backend
                .device()
                .volume(ChannelId::Input(0), pair)
                .expect("device send")
                > 0.1
        );

        backend.write_full_mixer();

        let actual = backend
            .device()
            .volume(ChannelId::Input(0), pair)
            .expect("device send");
        assert!(
            actual < 0.001,
            "an absent cell is off and must be written off, got {actual}"
        );
    }

    #[test]
    fn write_full_mixer_replays_the_server_cell_store_on_both_models() {
        use totalcontrol_core::RmeDevice as _;

        for device in [MockDevice::open_ucx().unwrap(), MockDevice::open_uc().unwrap()] {
            let mut backend = CoreBackend::new(device);
            let internal = display_to_internal(backend.device(), 0);
            let pair = internal / 2;
            backend
                .device_mut()
                .set_output_linked(pair, true)
                .expect("join the destination pair");
            backend
                .device_mut()
                .set_volume(ChannelId::Input(0), pair, 0.0)
                .expect("clear the device send");
            backend.set_cell(
                serialize::BLOCK_SOURCE_INPUT,
                0,
                2,
                -12.0,
                0.0,
                0.0,
            );
            assert_eq!(
                backend
                    .cells
                    .get(&(serialize::BLOCK_SOURCE_INPUT, 0, 2))
                    .map(|cell| cell.level),
                Some(-12.0)
            );
            assert!(!backend.device_mut().inputs()[0].mute);
            backend.write_full_mixer();
            let actual = backend
                .device()
                .volume(ChannelId::Input(0), pair)
                .expect("the device send exists");
            assert!(
                (actual - db_to_linear(-12.0)).abs() < 0.01,
                "full mixer replay must write the server cell, got {actual}"
            );
        }
    }

    #[test]
    fn write_full_mixer_replays_both_sides_of_a_split_destination() {
        use totalcontrol_core::RmeDevice as _;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, true)
            .expect("join the input pair");
        device
            .set_output_linked(1, false)
            .expect("split the AN 1/2 destination pair");
        let mut backend = CoreBackend::new(device);
        let left = wire_block(backend.device(), 2);
        let right = wire_block(backend.device(), 3);
        backend
            .device_mut()
            .set_matrix_cell(ChannelId::Input(0), left, 0.0)
            .expect("clear left");
        backend
            .device_mut()
            .set_matrix_cell(ChannelId::Input(1), right, 0.0)
            .expect("clear right");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -12.0, 0.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, 3, -18.0, 0.0, 0.0);
        backend.write_full_mixer();
        assert!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(0), left)
                .unwrap_or(0.0)
                > 0.0,
            "the left source reaches the left side"
        );
        assert!(
            backend
                .device()
                .matrix_cell(ChannelId::Input(1), right)
                .unwrap_or(0.0)
                > 0.0,
            "the odd source reaches the right side"
        );
    }

    #[test]
    fn a_typed_load_applies_the_mute_before_the_send() {
        use crate::record::f32_value;
        use crate::state_map::{cell_key, channel_key};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let send = cell_key(0, 2, 0, 0);
        let mute = channel_key(0, 0, 0x0002, 0);
        // The saved file lists the send first; the load law still applies the
        // mute before it.
        backend.load_state(&[(send, f32_value(-12.0)), (mute, f32_value(1.0))]);
        assert!(
            backend.device().inputs()[0].mute,
            "the saved mute is established first"
        );
        assert!(
            backend.device().matrix_cell(ChannelId::Input(0), 2).is_none(),
            "a muted source receives no device send during the load"
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).level,
            -12.0,
            "the stored send is retained"
        );
        assert_eq!(backend.load_failure(), None);
    }

    #[test]
    fn a_saved_join_of_a_talk_pair_is_reported_as_a_refusal() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().talk_channel = Some(2);
        backend
            .device_mut()
            .set_input_pair_linked(1, false)
            .expect("split input pair 1");
        assert!(backend.is_monitor_input_pair(1));
        assert!(!backend.device().input_pair_linked(1));
        let join = channel_key(0, 2, 0, 0);
        backend.load_state(&[(join, f32_value(1.0))]);
        assert_eq!(
            backend.load_failure(),
            Some(join),
            "a refused Talk pair join must stop a clean load"
        );
        assert!(!backend.device().input_pair_linked(1));
    }

    #[test]
    fn a_saved_split_of_a_monitor_pair_adopts_the_linked_pair() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pair = backend
            .factory_monitor_output_pair()
            .expect("the UCX has a factory Main Out pair");
        backend
            .device_mut()
            .set_output_linked(pair, true)
            .expect("join the monitor pair");
        assert!(backend.device().output_linked(pair));
        assert!(backend.is_monitor_output_pair(pair));
        let display =
            internal_to_display(&backend.device_mut().output_display_order(), pair);
        let split = channel_key(2, (display * 2) as u8, 0, 0);
        backend.load_state(&[(split, f32_value(0.0))]);
        assert_eq!(
            backend.load_failure(),
            None,
            "a saved Monitor split must not fail the load"
        );
        assert!(backend.device().output_linked(pair));
    }

    #[test]
    fn reset_balance_pan_centres_the_link_pans() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().reset_balance_pan = true;
        // A split source into a linked destination would normally be -1/+1.
        backend
            .device_mut()
            .set_output_linked(0, true)
            .expect("join output pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, 0.0, 0.0, 0.0);
        backend.normalise_source_pair(serialize::BLOCK_SOURCE_INPUT, 0, false);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).pan, 0.0);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2).pan, 0.0);
        // A join would normally write a signed balance.
        backend.normalise_source_pair(serialize::BLOCK_SOURCE_INPUT, 0, true);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).pan, 0.0);
        // The group-2 linked-source split branch uses the same preference.
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join input pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, 0.0, 0.0, 0.0);
        backend.normalise_output_pair(2, false);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).pan, 0.0);
        assert_eq!(backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 5).pan, 0.0);
    }

    #[test]
    fn a_joined_source_into_a_split_destination_adds_the_offset() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join input pair 0");
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split output pair 1");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -18.0, 0.0, 0.0);
        backend.normalise_output_pair(2, false);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&blob[&cell_key(0, 4, 0, 0)]),
            -11.98,
            "even level"
        );
        assert_eq!(
            value_f32(&blob[&cell_key(0, 5, 0, 0)]),
            -11.98,
            "odd level"
        );
        assert_eq!(value_f32(&blob[&cell_key(0, 4, 1, 0)]), -1.0);
        assert_eq!(value_f32(&blob[&cell_key(0, 5, 1, 0)]), 1.0);
    }

    #[test]
    fn the_main_display_pan_counts_only_linked_pairs() {
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split output pair 0");
        backend
            .device_mut()
            .set_output_linked(1, true)
            .expect("join output pair 1");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -10.0, 0.5, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -20.0, -0.5, 0.0);
        backend.recompute_main_display();
        // Pair 0 is split and the source pair is split, so its pan is not
        // counted.  Pair 1 is linked and supplies the whole pan mean.
        assert!((backend.main_cell(0, 0, 1) + 0.5).abs() < 0.001);
        assert!((backend.main_cell(0, 0, 0) + 10.0).abs() < 0.001);
    }

    #[test]
    fn the_main_display_stops_at_the_last_present_output_pair() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // At 2x the UCX presence row reports output pairs 0..6.  A send to
        // wire destinations 16..19 is routed but never scanned by
        // `cell_helper_a` (`cell_main_law_ucx.c` §5.2-§5.4).
        backend.device_mut().settings_mut().sample_rate = 96_000;
        backend
            .device_mut()
            .set_input_pair_linked(4, false)
            .expect("split input pair 4");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 8, 18, -9.0, -1.0, 0.0);
        backend.recompute_main_source(serialize::BLOCK_SOURCE_INPUT, 8);
        assert!(
            (backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 8, 0) + 65.0).abs() < 0.001,
            "wire destination 18 stays out of the Main level scan"
        );
        assert!(
            backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 8, 1).abs() < 0.001,
            "wire destination 18 stays out of the Main pan scan"
        );
    }

    #[test]
    fn the_live_main_display_skips_a_no_trim_destination() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        let output = display_to_internal(backend.device(), 4 - HARDWARE_DESTINATION_BASE);
        backend.device_mut().outputs_mut()[output].no_trim = true;
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -10.0, 0.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -5.0, 0.0, 0.0);
        backend.recompute_main_display();
        assert!(
            (backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0) + 10.0).abs() < 0.001,
            "a No Trim destination must not raise the Main display"
        );
    }

    #[test]
    fn a_no_trim_write_recomputes_the_main_display() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -10.0, 0.0, 0.0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 4, -5.0, 0.0, 0.0);
        let output = display_to_internal(backend.device(), 2);
        let key = channel_key(2, 2, 0x0012, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        assert!(
            (backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0) + 10.0).abs() < 0.001,
            "No Trim must remove the destination from the Main scan"
        );
        assert!(backend.device().outputs()[output].no_trim);
        backend.apply(&[(key, f32_value(0.0))]);
        assert!(
            (backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0) + 5.0).abs() < 0.001,
            "clearing No Trim must restore the destination to the Main scan"
        );
    }

    #[test]
    fn the_live_main_display_keeps_the_listen_source() {
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        backend.device_mut().settings_mut().listen_channel = Some(0);
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 0, 2, -20.0, 0.0, 0.0);
        backend.set_main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0, -12.0);
        backend.set_main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 1, -0.5);
        backend.recompute_main_display();
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 0), -12.0);
        assert_eq!(backend.main_cell(serialize::BLOCK_SOURCE_INPUT, 0, 1), -0.5);
    }

    #[test]
    fn a_reset_drops_seeded_cell_records() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Input 5 is the odd channel of a factory-linked pair, so the live
        // model does not emit this cell.
        let seeded = cell_key(5, 2, 0, 0);
        backend.remember_extra(seeded, f32_value(1.0));
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(!blob.contains_key(&seeded));
    }

    #[test]
    fn total_reset_restores_the_factory_links() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(4, false)
            .expect("unlink input pair 4");
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split output pair 0");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        assert!(backend.device().input_pair_linked(4));
        assert!(!backend.device().input_pair_linked(0));
        assert!(backend.device().output_linked(0));
        assert_eq!(
            backend.device().pan(ChannelId::Input(0), 0).unwrap(),
            0,
            "factory pans are centred"
        );
    }

    #[test]
    fn reset_4_keeps_the_display_monitor_pair_linked() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Main Out on the internal Phones pair. It is display pair 3 in the
        // playback row, while the output row addresses internal pair 0.
        backend.device_mut().settings_mut().main_out = Some(0);
        backend
            .device_mut()
            .set_playback_linked(3, true)
            .expect("link the Main Out playback pair");
        backend
            .device_mut()
            .set_playback_linked(0, false)
            .expect("split another playback pair");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(4.0))]);

        assert!(
            backend.device().playback_linked(3),
            "the display monitor pair stays linked"
        );
        assert!(
            !backend.device().playback_linked(0),
            "a non-monitor playback pair splits"
        );
        assert!(
            backend.device().output_linked(0),
            "the internal monitor output pair stays linked"
        );
    }

    #[test]
    fn reset_5_keeps_a_talk_or_listen_input_pair_split() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().talk_channel = Some(2);
        backend
            .device_mut()
            .set_input_pair_linked(1, false)
            .expect("split the Talk input pair");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5.0))]);
        assert!(
            !backend.device().input_pair_linked(1),
            "the Talk input pair keeps its link"
        );
        assert!(
            backend.device().input_pair_linked(0),
            "a non-monitor input pair joins"
        );
    }

    #[test]
    fn reset_channel_names_restores_the_factory_names() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            input.name = "Renamed".to_string();
        }
        let reset = [0x06, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(0.0))]);
        assert_eq!(backend.device().inputs()[0].name, "Mic 1");
    }

    #[test]
    fn total_reset_leaves_every_name_unchanged() {
        use crate::record::f32_value;
        use crate::serialize::block5_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            input.name = "Renamed".to_string();
        }
        // A preset slot name is a 32-byte buffer, committed by chunk 7.
        let mut slot = [0u8; 32];
        slot[..6].copy_from_slice(b"Saved\0");
        for chunk in 0..8u16 {
            let property = 0x0014 + 0x100 * chunk;
            let start = chunk as usize * 4;
            let mut value = [0u8; 4];
            value.copy_from_slice(&slot[start..start + 4]);
            backend.apply(&[(block5_key(property), value)]);
        }

        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        assert_eq!(backend.device().inputs()[0].name, "Renamed");
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for chunk in 0..8u16 {
            let property = 0x0014 + 0x100 * chunk;
            let start = chunk as usize * 4;
            assert_eq!(
                blob[&block5_key(property)],
                slot[start..start + 4],
                "block-5 slot chunk {chunk} survived Total Reset"
            );
        }
    }

    #[test]
    fn the_served_sample_rate_follows_the_model() {
        use crate::record::{f32_value, value_f32};
        use crate::serialize::block5_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // A seed can carry a stale 96k status record.  The live model rate
        // (48k) is what the client must see.
        backend.load_state(&[(block5_key(0x0004), f32_value(5.0))]);
        backend.device_mut().settings_mut().sample_rate = 48_000;
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&block5_key(0x0004)]), 2.0);
    }

    #[test]
    fn clearing_the_cue_target_serves_main_out() {
        use crate::record::{f32_value, value_f32};

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(
            crate::serialize::block3_key(0x0019),
            f32_value(-1.0),
        )]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0019)]),
            0.0
        );
    }

    #[test]
    fn a_stale_link_leaf_is_reconciled_from_the_device() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split PH 7/8");
        // A stale cache says the pair is linked although the device is split.
        backend.sync_link_with(Family::Output, 6, true, Sync::InSync);

        // Any apply reconciles the whole link set from the device.
        backend.apply(&[(
            crate::serialize::block3_key(0x0022),
            f32_value(0.0),
        )]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&channel_key(BLOCK_OUTPUT, 6, 0, 0)]),
            0.0,
            "the base link must follow the device"
        );
        assert_eq!(
            value_f32(&records[&channel_key(BLOCK_OUTPUT, 7, 0, 0)]),
            0.0,
            "a split pair serves both link records"
        );
    }

    #[test]
    fn linking_the_split_phones_folds_the_source_pans_and_hides_the_odd_row() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // PH 7/8 is internal output pair 0, display pair 3: destinations 8/9.
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split PH 7/8");
        // A linked playback pair sends through the two mono rows with hard
        // pans, as a split submix does.
        backend.set_cell(1, 0, 8, 0.0, -1.0, 0.0);
        backend.set_cell(1, 0, 9, 0.0, 1.0, 0.0);

        // Link PH 7/8 before it is assigned to the Control Room.
        backend.apply(&[(channel_key(BLOCK_OUTPUT, 6, 0, 0), f32_value(1.0))]);
        assert!(backend.device().output_linked(0));

        let pan = backend.cell(1, 0, 8).pan;
        assert!(
            pan.abs() < 0.01,
            "the two mono pans must fold to the pair balance, got {pan}"
        );
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&channel_key(BLOCK_OUTPUT, 6, 0, 0)]),
            1.0
        );
        assert!(
            !records.contains_key(&channel_key(BLOCK_OUTPUT, 7, 0, 0)),
            "a linked pair serves only the base link record"
        );
    }

    #[test]
    fn assigning_main_relinks_the_chosen_mono_pair() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split phones pair");
        assert!(!backend.device().output_linked(0));

        let changed = backend.apply(&[(
            crate::serialize::block3_key(0x0011),
            f32_value(6.0),
        )]);
        let link_key = channel_key(crate::state_map::BLOCK_OUTPUT, 6, 0, 0);
        assert!(changed.contains(&(link_key, f32_value(1.0))));
        assert!(backend.device().output_linked(0));
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&link_key]),
            1.0,
            "the served PH7/8 link must be linked"
        );
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0011)]),
            6.0
        );
    }

    #[test]
    fn clearing_main_out_is_ignored() {
        use crate::record::{f32_value, value_f32};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(
            crate::serialize::block3_key(0x0011),
            f32_value(-1.0),
        )]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // Main Out is always assigned; the served value is the factory pair.
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0011)]),
            6.0
        );
    }

    #[test]
    fn assigning_main_after_a_split_record_serves_the_linked_pair() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Move the Main Out assignment away so PH7/8 is not a Monitor pair
        // and the split applies.  The assignment below relinks it.
        backend.device_mut().settings_mut().main_out = Some(1);
        let link_key = channel_key(BLOCK_OUTPUT, 6, 0, 0);
        backend.apply(&[(link_key, f32_value(0.0))]);
        assert!(!backend.device().output_linked(0));

        // Assigning the split pair relinks it.  The served link must follow
        // the device, not the stale model leaf from the split.
        backend.apply(&[(
            crate::serialize::block3_key(0x0011),
            f32_value(6.0),
        )]);
        assert!(backend.device().output_linked(0));
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&link_key]),
            1.0,
            "the served PH7/8 link must follow the assignment relink"
        );
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0011)]),
            6.0
        );
    }

    #[test]
    fn an_output_pfl_record_stores_the_leaf_only() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;

        // The reference stores an output PFL record as a plain leaf.  It
        // does not activate the cue channel; block-3 property 0x0018 is a
        // separate write.  Verified on the UC.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display channel 8 is display pair 4.
        let key = channel_key(BLOCK_OUTPUT, 8, 0x000a, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(backend.device().cue(), None);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), 1.0);
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            -1.0
        );

        backend.apply(&[(key, f32_value(0.0))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), 0.0);
        assert_eq!(value_f32(&records[&crate::serialize::block3_key(0x0018)]), -1.0);
    }

    #[test]
    fn cue_channel_record_activates_and_releases_the_cue() {
        use crate::record::{f32_value, value_f32};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display channel 6 is Phones left (internal channel 0).
        backend.apply(&[(crate::serialize::block3_key(0x0018), f32_value(6.0))]);
        assert_eq!(backend.device().cue(), Some(0));
        assert!(backend.device().outputs()[0].cue);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            6.0
        );

        backend.apply(&[(crate::serialize::block3_key(0x0018), f32_value(-1.0))]);
        assert_eq!(backend.device().cue(), None);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            -1.0
        );
    }

    #[test]
    fn an_odd_output_pfl_record_stores_the_leaf_on_its_side() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // AN 5/6 is internal output pair 3.  Split it, then write the odd
        // side's PFL leaf (display 5): the leaf stores on that side and no
        // cue channel is activated.
        backend
            .device_mut()
            .set_output_linked(3, false)
            .expect("split AN 5/6");
        let key = channel_key(BLOCK_OUTPUT, 5, 0x000a, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(backend.device().cue(), None);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), 1.0);
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            -1.0
        );

        backend.apply(&[(key, f32_value(0.0))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), 0.0);
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            -1.0
        );
    }

    #[test]
    fn assigning_phones_relinks_the_chosen_mono_pair() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Display channel 8 is display pair 4; the UCX order puts that at
        // internal pair 4.
        backend
            .device_mut()
            .set_output_linked(4, false)
            .expect("split the target pair");
        assert!(!backend.device().output_linked(4));

        let changed = backend.apply(&[(
            crate::serialize::block3_key(0x0013),
            f32_value(8.0),
        )]);
        let link_key = channel_key(crate::state_map::BLOCK_OUTPUT, 8, 0, 0);
        assert!(changed.contains(&(link_key, f32_value(1.0))));
        assert!(backend.device().output_linked(4));
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&link_key]),
            1.0,
            "the served Phones pair link must be linked"
        );
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0013)]),
            8.0
        );
    }

    #[test]
    fn set_output_volumes_zeroes_every_output_except_main() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The host MainChannel is a display channel; the model stores the
        // internal pair. On the UCX the display order is identity, so the
        // host MainChannel 6 is internal pair 3, channels 6 and 7.
        backend.device_mut().settings_mut().main_out = Some(3);
        backend
            .device_mut()
            .set_volume(ChannelId::Output(0), 0, 0.25)
            .expect("set volume");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(4000.0))]);
        assert!((backend.device().outputs()[0].volume - 1.0).abs() < 1e-6);
        let recall = super::db_to_linear(backend.device().settings().recall_db);
        assert!(
            (backend.device().outputs()[6].volume - recall).abs() < 1e-6,
            "Main Out channel 6 must carry the recall level {recall}"
        );
    }

    #[test]
    fn clear_effects_resets_eq_and_dynamics() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            if let Some(eq) = input.eq.as_mut() {
                eq.enabled = true;
            }
            if let Some(dynamics) = input.dynamics.as_mut() {
                dynamics.on = true;
            }
        }
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(1.0))]);
        let input = &backend.device().inputs()[0];
        assert!(!input.eq.as_ref().is_some_and(|eq| eq.enabled));
        assert!(!input.dynamics.as_ref().is_some_and(|d| d.on));
    }

    #[test]
    fn total_reset_restores_every_strip_field() {
        use crate::record::f32_value;
        use totalcontrol_core::channel::EqBandType;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        let clean = crate::serialize::serialize(backend.device());

        for input in backend.device_mut().inputs_mut() {
            input.mute = true;
            input.phase = true;
            input.width = -0.5;
            input.pfl = true;
            input.record = true;
            input.fx_send_db = -10.0;
            input.autoset = true;
            input.phantom = true;
            input.pad = true;
            input.instrument = true;
            input.ms_proc = true;
            if let Some(gain) = input.gain.as_mut() {
                *gain = 5;
            }
            input.ref_level = 2;
            if let Some(eq) = input.eq.as_mut() {
                eq.enabled = true;
                eq.low_cut_enabled = true;
                eq.bands[0].band_type = EqBandType::Bell;
                eq.bands[0].q = 2.0;
            }
            if let Some(dynamics) = input.dynamics.as_mut() {
                dynamics.on = true;
                dynamics.gain_db = 6.0;
            }
        }
        for playback in backend.device_mut().playbacks_mut() {
            playback.mute = true;
            playback.phase = true;
            playback.width = -0.5;
            playback.pfl = true;
            playback.record = true;
            playback.fx_send_db = -10.0;
            playback.ms_proc = true;
            playback.talkback_select = 3;
        }
        for output in backend.device_mut().outputs_mut() {
            output.mute = true;
            output.phase_l = true;
            output.phase_r = true;
            output.width = -0.5;
            output.pfl = true;
            output.record = true;
            output.ms_proc = true;
            output.fx_return_db = -12.0;
            output.ref_level = 2;
            output.talkback_select = 3;
            output.balance = 40;
            output.volume = 0.25;
            if let Some(eq) = output.eq.as_mut() {
                eq.enabled = true;
                eq.bands[0].q = 2.0;
            }
            if let Some(dynamics) = output.dynamics.as_mut() {
                dynamics.on = true;
            }
        }
        let _ = backend
            .device_mut()
            .set_solo_at(ChannelId::Input(0), 1, true);

        backend.apply(&[(reset, f32_value(5002.0))]);
        let after = crate::serialize::serialize(backend.device());
        assert_eq!(clean, after, "Total Reset left a strip field dirty");
    }

    #[test]
    fn reset_1_keeps_the_main_display() {
        use crate::record::f32_value;
        // Family 0 resets have no Main pass in reset_mix.  A Main row set by
        // an earlier action must survive the effects reset.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.set_cell(0, 7, 0, -4.3, 1.0, 0.0);
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(1.0))]);
        let cell = backend.cell(0, 7, 0);
        assert!((cell.level - -4.3).abs() < 0.01, "level {}", cell.level);
        assert!((cell.pan - 1.0).abs() < 0.01, "pan {}", cell.pan);
    }

    #[test]
    fn a_playback_mute_keeps_the_cell_store() {
        use crate::record::{f32_value, parse_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.set_cell(serialize::BLOCK_SOURCE_INPUT, 1, 6, 6.02, 0.5, 0.0);
        let key = parse_key("0200e010").expect("playback 14 mute");
        backend.apply(&[(key, f32_value(1.0))]);
        let cell = backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 6);
        assert!((cell.level - 6.02).abs() < 0.001, "level {}", cell.level);
        assert!((cell.pan - 0.5).abs() < 0.001, "pan {}", cell.pan);
    }

    #[test]
    fn reset_4_matches_the_recorded_campaign_cells() {
        use crate::record::{f32_value, parse_key, value_f32};
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let mut apply = |key: &str, value: f32| {
            backend.apply(&[(parse_key(key).expect("key"), f32_value(value))]);
        };
        // Total Reset establishes the campaign start.
        apply("050000d0", 5002.0);
        apply("060000d0", 0.0);
        // The recorded campaign of the deterministic seed-3 trial.
        for (key, value) in [
            ("000a0ec0", -10.5),
            ("010a0e40", -0.14999999105930328),
            ("00060ec0", -42.900001525878906),
            ("000020a0", 0.0),
            ("02006090", 1.0),
            ("010c00c0", -0.6299999952316284),
            ("010e0ec0", -0.7999999523162842),
            ("0200c090", 1.0),
            ("000210c1", -32.70000076293945),
            ("01021041", -0.07999999821186066),
            ("00061041", -4.200000286102295),
            ("00000080", 1.0),
        ] {
            apply(key, value);
        }
        // Reset Mix 4.
        apply("050000d0", 4.0);
        apply("060000d0", 0.0);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for (key, expected) in [
            ("00000f40", -11.91162109375), // input 15 -> dest 0
            ("01000e40", 0.0),             // input 14 -> dest 0 pan
            ("01000fc0", 0.0),             // input 15 -> dest 0 pan
            ("010b0ec0", 0.0),             // input 14 -> dest 11 pan
            ("010b0f40", 0.0),             // input 15 -> dest 11 pan
            ("000b0fc0", -11.91162109375), // input 15 -> dest 11
            ("010d0040", 0.0),             // input 0 -> dest 13 pan
            ("010f0e40", 0.0),             // input 14 -> dest 15 pan
            ("010f0fc0", 0.0),             // input 15 -> dest 15 pan
            ("00020041", 0.0),             // playback 0 -> dest 2
            ("000201c1", -300.0),          // playback 1 -> dest 2
            ("000210c1", -32.70000076293945),
            ("00021141", -300.0),
            ("000300c1", -300.0),
            ("00030141", 0.0),
            ("00031041", -300.0),
            ("000311c1", -33.42424392700195),
            ("00060441", 0.0), // playback 4 -> dest 6
            ("000605c1", -300.0),
            ("00061041", -4.200000286102295),
            ("000611c1", -300.0),
        ] {
            let key = parse_key(key).expect("key");
            let value = served.get(&key).copied().expect("served cell");
            assert!(
                (value_f32(&value) - expected).abs() < 0.01,
                "{:?}: {} != {expected}",
                key,
                value_f32(&value)
            );
        }
    }

    #[test]
    fn total_reset_unmutes_an_output_after_a_client_mute() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(2, 4, 0x0002, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(!changed.is_empty(), "the mute did not apply");
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        let served = served_records(&backend.blob());
        assert_eq!(
            served.get(&key).copied(),
            Some(f32_value(0.0)),
            "Total Reset left output 4 muted"
        );
    }

    #[test]
    fn total_reset_without_room_eq_keeps_mute_and_gain() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(5002.0))]);
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            input.mute = true;
            if let Some(gain) = input.gain.as_mut() {
                *gain = 5;
            }
            if let Some(eq) = input.eq.as_mut() {
                eq.enabled = true;
            }
            input.fx_send_db = -10.0;
        }
        if let Some(playback) = backend.device_mut().playbacks_mut().get_mut(0) {
            playback.fx_send_db = -10.0;
        }
        if let Some(output) = backend.device_mut().outputs_mut().get_mut(0) {
            output.mute = true;
            if let Some(eq) = output.eq.as_mut() {
                eq.enabled = true;
            }
        }
        backend.apply(&[(reset, f32_value(5003.0))]);
        let input = &backend.device().inputs()[0];
        assert!(input.mute, "input mute must survive 5003");
        assert_eq!(input.gain, Some(5), "input gain must survive 5003");
        assert!(!input.eq.as_ref().is_some_and(|eq| eq.enabled));
        assert_eq!(input.fx_send_db, -300.0);
        assert_eq!(backend.device().playbacks()[0].fx_send_db, -300.0);
        let output = &backend.device().outputs()[0];
        assert!(output.mute, "output mute must survive 5003");
        assert!(!output.eq.as_ref().is_some_and(|eq| eq.enabled));
    }

    #[test]
    fn every_reset_opcode_is_idempotent() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        for op in crate::reset_ops::OPS {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            backend.apply(&[(reset, f32_value(op.code as f32))]);
            let once: std::collections::BTreeMap<_, _> =
                crate::record::decode_records(&crate::serialize::serialize(backend.device()))
                    .into_iter()
                    .collect();
            backend.apply(&[(reset, f32_value(op.code as f32))]);
            let twice: std::collections::BTreeMap<_, _> =
                crate::record::decode_records(&crate::serialize::serialize(backend.device()))
                    .into_iter()
                    .collect();
            let diffs: Vec<String> = once
                .iter()
                .filter(|(key, value)| twice.get(*key) != Some(*value))
                .map(|(key, value)| {
                    format!(
                        "{:02x?} {:?} -> {:?}",
                        key,
                        value,
                        twice.get(key)
                    )
                })
                .collect();
            assert!(
                diffs.is_empty(),
                "opcode {} is not idempotent: {diffs:?}",
                op.code
            );
        }
    }

    #[test]
    fn the_projected_mixer_validates() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        validate_mixer(&backend.state, profile).expect("the projection is valid");
    }

    #[test]
    fn a_typed_mixer_with_an_unknown_channel_is_rejected() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let profile = mixer_profile::for_device(&device);
        let mut mixer = MixerState::default();
        mixer.channels.insert(
            crate::mixer_model::ChannelId::new(Family::Input, 999, 0),
            crate::mixer_model::ChannelState::default(),
        );
        assert!(validate_mixer(&mixer, profile).is_err());
    }

    #[test]
    fn a_typed_mixer_with_a_non_finite_value_is_rejected() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let profile = mixer_profile::for_device(&device);
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let mut mixer = MixerState::default();
        let mut channel = crate::mixer_model::ChannelState::default();
        channel.fields.insert(
            FieldId::Width,
            FieldValue {
                value: Value::Number(f32::NAN),
                meta: ValueMeta::default(),
            },
        );
        mixer.channels.insert(id, channel);
        assert!(validate_mixer(&mixer, profile).is_err());
    }

    #[test]
    fn a_typed_mixer_with_a_cell_on_an_unknown_output_is_rejected() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let profile = mixer_profile::for_device(&device);
        let source = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let mut mixer = MixerState::default();
        mixer.cells.insert(
            (
                Source::Channel(source),
                Destination::Output(crate::mixer_model::ChannelId::new(
                    Family::Output,
                    999,
                    0,
                )),
            ),
            CellState::default(),
        );
        assert!(validate_mixer(&mixer, profile).is_err());
    }

    #[test]
    fn the_typed_document_does_not_persist_the_main_cache() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let host = backend.host_document();
        assert!(
            host.cells.iter().all(|cell| cell.destination != 0),
            "the Main row is derived, not a persisted host cell"
        );
    }

    #[test]
    fn a_scene_apply_reports_the_applied_prefix_and_failed_address() {
        use crate::record::{encode_records, f32_value};
        use crate::state_map::channel_key;

        // The UCX has no PAD switch.  The record validates against the
        // registry and then the device write is rejected, which is the
        // partial-failure path a scene apply must report.
        let scene = encode_records(&[
            (channel_key(0, 0, 0x0002, 0), f32_value(1.0)),
            (channel_key(0, 0, 0x0014, 0), f32_value(1.0)),
        ]);
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let report = backend.apply_scene(&scene).expect("apply");
        assert_eq!(report.status, ApplyStatus::Partial);
        assert_eq!(report.failed, Some(channel_key(0, 0, 0x0014, 0)));
        assert!(report.applied <= 1);
        assert!(
            backend.device().inputs()[0].mute,
            "the valid prefix before the failure is applied"
        );
    }

    #[test]
    fn a_complete_scene_apply_and_a_second_apply_produce_the_same_served_state() {
        use crate::record::{decode_records, f32_value};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        source.apply(&[(channel_key(0, 0, 0x0002, 0), f32_value(1.0))]);
        let scene = source.persist_live_state();

        let mut target = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let first = target.apply_scene(&scene).expect("first apply");
        assert_eq!(first.status, ApplyStatus::Complete);
        assert_eq!(first.failed, None);
        let before: std::collections::BTreeMap<_, _> = decode_records(&target.blob())
            .into_iter()
            .filter(|(key, _)| *key != crate::record::SEQUENCE_KEY)
            .collect();
        let second = target.apply_scene(&scene).expect("second apply");
        assert_eq!(second.status, ApplyStatus::Complete);
        let after: std::collections::BTreeMap<_, _> = decode_records(&target.blob())
            .into_iter()
            .filter(|(key, _)| *key != crate::record::SEQUENCE_KEY)
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn adat_channels_are_retained_across_a_rate_band_change() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let adat = profile
            .channels
            .iter()
            .find(|channel| channel.name == "ADAT 7" && channel.id.family == Family::Input)
            .expect("ADAT 7 input")
            .id;
        backend.state.channels.entry(adat).or_default().fields.insert(
            FieldId::Label,
            FieldValue {
                value: Value::Text("ADAT 7".into()),
                meta: ValueMeta::new(
                    Authority::Host,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                ),
            },
        );
        let at_48 = mixer_profile::present_channels(profile, 48_000);
        let at_96 = mixer_profile::present_channels(profile, 96_000);
        assert!(at_48.contains(&adat));
        assert!(!at_96.contains(&adat));
        let scene = backend.persist_live_state();

        assert!(backend.note_configuration(&at_96));
        assert!(!backend.state.channels.contains_key(&adat));
        assert!(backend.retained.channels.contains_key(&adat));
        let report = backend.apply_scene(&scene).expect("apply at 96 kHz");
        assert_eq!(report.status, ApplyStatus::Complete);
        let retained = backend
            .retained
            .channels
            .get(&adat)
            .and_then(|channel| channel.fields.get(&FieldId::Label))
            .and_then(|field| match &field.value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            });
        assert_eq!(retained, Some("ADAT 7"));

        assert!(backend.note_configuration(&at_48));
        let restored = backend
            .state
            .channels
            .get(&adat)
            .and_then(|channel| channel.fields.get(&FieldId::Label))
            .and_then(|field| match &field.value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            });
        assert_eq!(restored, Some("ADAT 7"));
    }

    #[test]
    fn the_configuration_source_triggers_one_reconfigure() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let all: Vec<_> = profile.channels.iter().map(|channel| channel.id).collect();
        let input = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let reduced: Vec<_> = all
            .iter()
            .copied()
            .filter(|id| *id != input)
            .collect();

        assert!(backend.note_configuration(&reduced));
        assert!(!backend.state.channels.contains_key(&input));
        assert!(!backend.note_configuration(&reduced));
        assert!(backend.note_configuration(&all));
        assert!(backend.state.channels.contains_key(&input));
    }

    #[test]
    fn reconfigure_retains_absent_channels_and_restores_them() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let all: Vec<_> = profile.channels.iter().map(|channel| channel.id).collect();
        let input = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let reduced: Vec<_> = all
            .iter()
            .copied()
            .filter(|id| *id != input)
            .collect();
        let cell = backend
            .state
            .cells
            .keys()
            .find(|(source, destination)| {
                matches!(source, Source::Channel(id) if *id == input)
                    && !matches!(destination, Destination::Main)
            })
            .copied()
            .expect("input hardware cell");

        backend.reconfigure(&reduced);
        assert!(!backend.state.channels.contains_key(&input));
        assert!(backend.retained.channels.contains_key(&input));
        assert!(!backend.state.cells.contains_key(&cell));
        assert!(backend.retained.cells.contains_key(&cell));

        backend.reconfigure(&all);
        assert!(backend.state.channels.contains_key(&input));
        assert!(!backend.retained.channels.contains_key(&input));
        assert!(backend.state.cells.contains_key(&cell));
        assert!(!backend.retained.cells.contains_key(&cell));
    }

    #[test]
    fn a_typed_document_round_trips_the_retained_store() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let input = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let mut channel = crate::mixer_model::ChannelState::default();
        channel.fields.insert(
            FieldId::Label,
            FieldValue {
                value: Value::Text("retained".into()),
                meta: ValueMeta::default(),
            },
        );
        backend.retained.channels.insert(input, channel);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            restored.retained.channels[&input].fields[&FieldId::Label].value,
            Value::Text("retained".into())
        );
    }

    #[test]
    fn every_reset_action_reaches_its_postcondition() {
        for op in crate::reset_ops::OPS {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            let action = crate::reset_action::get(op.code).expect("action");
            assert!(backend.run_reset(op.code as f32), "code {}", op.code);
            assert_eq!(
                backend.verify_reset(action),
                WriteOutcome::Acked,
                "postcondition for {}",
                op.code
            );
        }
    }

    #[test]
    fn reset_postconditions_match_the_measured_law() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];

        // 4000: output volumes only. Main Out carries the recall level, every
        // other output is unity, pan centre; strips are untouched.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(3);
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            input.mute = true;
            if let Some(eq) = input.eq.as_mut() {
                eq.enabled = true;
            }
        }
        for output in backend.device_mut().outputs_mut() {
            output.volume = 0.25;
            output.balance = 40;
        }
        backend.apply(&[(reset, f32_value(4000.0))]);
        let recall = super::db_to_linear(backend.device().settings().recall_db);
        for (index, output) in backend.device().outputs().iter().enumerate() {
            let expected = if index / 2 == 3 { recall } else { 1.0 };
            assert!((output.volume - expected).abs() < 1e-6, "output {index}");
            assert_eq!(output.balance, 0, "output {index} pan");
        }
        assert!(backend.device().inputs()[0].mute);
        assert!(backend.device().inputs()[0]
            .eq
            .as_ref()
            .is_some_and(|eq| eq.enabled));

        // 1 and 7: channel effects and the four extras, no fader change.
        for code in [1.0, 7.0] {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
                input.phase = true;
                input.ms_proc = true;
                input.width = -0.5;
                input.fx_send_db = -10.0;
                if let Some(eq) = input.eq.as_mut() {
                    eq.enabled = true;
                }
                if let Some(dynamics) = input.dynamics.as_mut() {
                    dynamics.on = true;
                }
            }
            if let Some(output) = backend.device_mut().outputs_mut().get_mut(0) {
                output.volume = 0.25;
                output.phase_l = true;
                if let Some(eq) = output.eq.as_mut() {
                    eq.enabled = true;
                }
            }
            backend.apply(&[(reset, f32_value(code))]);
            let input = &backend.device().inputs()[0];
            assert!(!input.phase && !input.ms_proc, "opcode {code} phase/ms");
            assert_eq!(input.width, 1.0, "opcode {code} width");
            assert_eq!(input.fx_send_db, -300.0, "opcode {code} FX send");
            assert!(!input.eq.as_ref().is_some_and(|eq| eq.enabled));
            assert!(!input.dynamics.as_ref().is_some_and(|d| d.on));
            let output = &backend.device().outputs()[0];
            assert!(!output.phase_l, "opcode {code} output phase");
            assert!(!output.eq.as_ref().is_some_and(|eq| eq.enabled));
            assert_eq!(output.volume, 0.25, "opcode {code} must not touch faders");
        }

        // 1000: clear cells and reset width. The Main display falls back to
        // its default (input -65 dB), not -300.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        if let Some(input) = backend.device_mut().inputs_mut().get_mut(0) {
            input.width = -0.5;
        }
        backend.apply(&[(reset, f32_value(1000.0))]);
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), 2)
            .is_none());
        assert_eq!(backend.device().inputs()[0].width, 1.0);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&cell_key(0, 0, 0, 0)], f32_value(-65.0));

        // 2000/3000: straight playback, width, and the Main mix for 3000.
        for code in [2000.0, 3000.0] {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            backend.device_mut().settings_mut().main_out = Some(3);
            backend.apply(&[(reset, f32_value(code))]);
            let blob: std::collections::BTreeMap<_, _> =
                decode_records(&backend.blob()).into_iter().collect();
            let straight = blob[&cell_key(0, 2, 0, 1)];
            assert!(
                value_f32(&straight) >= -0.01,
                "opcode {code} straight playback level is {:?} dB",
                value_f32(&straight)
            );
            assert_eq!(backend.device().inputs()[0].width, 1.0);
            let main = blob[&cell_key(0, 0, 0, 1)];
            assert_eq!(value_f32(&main), 0.0, "opcode {code} Main mix");
        }

        // 4/5/6: exact link transitions. Value 6 links playbacks.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for pair in 0..(backend.device().inputs().len() + 1) / 2 {
            let _ = backend.device_mut().set_input_pair_linked(pair, true);
            let _ = backend.device_mut().set_playback_linked(pair, true);
            let _ = backend.device_mut().set_output_linked(pair, true);
        }
        backend.apply(&[(reset, f32_value(4.0))]);
        assert!(!backend.device().input_pair_linked(0));
        assert!(!backend.device().playback_linked(0));
        assert!(
            backend.device().output_linked(0),
            "the factory Main Out pair is protected from the split"
        );
        backend.apply(&[(reset, f32_value(5.0))]);
        assert!(backend.device().input_pair_linked(0));
        assert!(backend.device().playback_linked(0));
        assert!(backend.device().output_linked(0));
        backend.apply(&[(reset, f32_value(6.0))]);
        assert!(!backend.device().input_pair_linked(0));
        assert!(backend.device().playback_linked(0));
        assert!(backend.device().output_linked(0));

        // 5002: field pass, settings table, Main recall, solos.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(3);
        backend.device_mut().settings_mut().dim = true;
        backend.device_mut().settings_mut().mute_fx = true;
        backend.device_mut().settings_mut().recall_db = -3.0;
        backend
            .device_mut()
            .set_solo_at(ChannelId::Input(0), 1, true)
            .expect("solo");
        backend.apply(&[(reset, f32_value(5002.0))]);
        assert!(!backend.device().settings().dim);
        assert!(!backend.device().settings().mute_fx);
        assert_eq!(backend.device().settings().recall_db, -10.0);
        let recall = super::db_to_linear(-10.0);
        let main = backend.device().settings().main_out.expect("main out");
        for (index, output) in backend.device().outputs().iter().enumerate() {
            let expected = if index / 2 == main { recall } else { 1.0 };
            assert!((output.volume - expected).abs() < 1e-6, "output {index}");
        }

        // 5003: the same field pass and routing, every fader at 0 dB, no
        // settings reset and no link reset.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(3);
        backend.device_mut().settings_mut().dim = true;
        for output in backend.device_mut().outputs_mut() {
            output.volume = 0.25;
        }
        backend.apply(&[(reset, f32_value(5003.0))]);
        for (index, output) in backend.device().outputs().iter().enumerate() {
            assert!((output.volume - 1.0).abs() < 1e-6, "5003 output {index}");
        }
        assert!(
            backend.device().settings().dim,
            "5003 must not reset the block-3 settings table"
        );
    }


    /// Reset 2000 routes playback to the matching output.  At 2x the UCX
    /// presence row reports output pairs 0..6, so the last pair is routed at
    /// 0 dB but stays out of the Main display.
    #[test]
    fn reset_2000_routes_the_last_output_pair_without_scanning_it() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().sample_rate = 96_000;
        // The capture has playback pair 7 linked, playback pair 8 split, and
        // output pairs 7 and 8 split.
        backend
            .device_mut()
            .set_playback_linked(7, true)
            .expect("link playback 14/15");
        backend
            .device_mut()
            .set_playback_linked(8, false)
            .expect("split playback 16/17");
        backend
            .device_mut()
            .set_output_linked(7, false)
            .expect("split output 16/17");
        backend
            .device_mut()
            .set_output_linked(8, false)
            .expect("split output 18/19");
        backend.apply(&[(reset, f32_value(2000.0))]);

        let block = serialize::BLOCK_SOURCE_PLAYBACK;
        assert_eq!(backend.cell(block, 14, 16).level, 0.0);
        assert_eq!(backend.cell(block, 14, 17).level, 0.0);
        assert_eq!(backend.cell(block, 16, 18).level, 0.0);
        assert_eq!(backend.cell(block, 17, 19).level, 0.0);
        for source in [14, 16, 17] {
            assert_eq!(
                backend.main_cell(block, source, 0),
                -65.0,
                "playback {source} Main display must stay at the floor"
            );
        }

        // At 1x the presence row scans pairs 0..8, so the same routed cells
        // raise the Main display.
        backend.device_mut().settings_mut().sample_rate = 48_000;
        backend.recompute_main_display();
        for source in [14, 16, 17] {
            assert_eq!(
                backend.main_cell(block, source, 0),
                0.0,
                "playback {source} Main display must scan pair 7/8 at 1x"
            );
        }
    }

    /// Total Reset resets block-3 0x0018 to -1.  The record is served from
    /// the cue field, so the reset must release the active cue as well.
    #[test]
    fn total_reset_clears_the_cue_channel() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, BLOCK_OUTPUT};
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.set_output_cue(8, true);
        assert!(backend.device().cue().is_some(), "cue precondition");
        backend.apply(&[(reset, f32_value(5002.0))]);
        assert_eq!(backend.device().cue(), None);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0018)]),
            -1.0
        );
    }

    /// A reset clears the solo flag in the model, including the Main row that
    /// has no hardware destination cell to reconcile.
    #[test]
    fn reset_clears_a_loaded_cell_solo_flag() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for code in [1000.0, 2000.0, 3000.0, 5002.0, 5003.0] {
            backend.apply(&[(cell_key(0, 0, 2, 0), f32_value(64.0))]);
            backend.apply(&[(cell_key(0, 0, 2, 1), f32_value(64.0))]);
            backend.apply(&[(reset, f32_value(code))]);
            let records: std::collections::BTreeMap<_, _> =
                decode_records(&backend.blob()).into_iter().collect();
            assert_eq!(
                value_f32(&records[&cell_key(0, 0, 2, 0)]),
                0.0,
                "opcode {code} must clear the Main-row solo flag"
            );
            assert_eq!(
                value_f32(&records[&cell_key(0, 0, 2, 1)]),
                0.0,
                "opcode {code} must clear the hardware-cell solo flag"
            );
        }
    }

    fn group_members(
        backend: &CoreBackend<MockDevice>,
        family: Family,
        indexes: &[usize],
    ) -> std::collections::BTreeSet<crate::mixer_model::ChannelId> {
        let profile = mixer_profile::for_device(backend.device());
        indexes
            .iter()
            .filter_map(|&index| mixer_projection::family_id(profile, family, index))
            .collect()
    }

    #[test]
    fn a_mute_group_mutes_members_without_changing_their_individual_record() {
        use crate::groups::GroupKind;
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let members = group_members(&backend, Family::Input, &[0, 2, 4]);
        assert!(backend.set_group_members(GroupKind::Mute, 0, members.clone()));
        backend.apply(&[(
            crate::serialize::block3_key(0x0003),
            f32_value(1.0),
        )]);
        assert!(backend.groups.flag(GroupKind::Mute, 0));
        assert!(members
            .iter()
            .all(|member| backend.groups.mute_override(*member)));
        for member in &members {
            assert_eq!(backend.model_bool(*member, FieldId::Mute), Some(false));
        }

        for index in [0, 2, 4] {
            assert!(backend.device().inputs()[index].mute, "input {index}");
        }
        assert!(!backend.device().inputs()[1].mute);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for index in [0, 2, 4] {
            assert_eq!(
                value_f32(&records[&channel_key(0, index as u8, 0x0002, 0)]),
                0.0,
                "the served individual mute of input {index} stays 0"
            );
        }
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0003)]),
            1.0
        );

        backend.apply(&[(
            crate::serialize::block3_key(0x0003),
            f32_value(0.0),
        )]);
        for index in [0, 2, 4] {
            assert!(!backend.device().inputs()[index].mute, "input {index}");
        }
    }

    #[test]
    fn a_group_override_survives_an_individual_unmute() {
        use crate::groups::GroupKind;
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let members = group_members(&backend, Family::Input, &[0, 2]);
        backend.set_group_members(GroupKind::Mute, 0, members);
        backend.apply(&[(
            crate::serialize::block3_key(0x0003),
            f32_value(1.0),
        )]);

        let an1 = channel_key(0, 0, 0x0002, 0);
        backend.apply(&[(an1, f32_value(0.0))]);
        assert!(
            backend.device().inputs()[0].mute,
            "the group still mutes input 0"
        );
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&an1]), 0.0);

        backend.apply(&[(an1, f32_value(1.0))]);
        assert_eq!(
            value_f32(
                &decode_records(&backend.blob())
                    .into_iter()
                    .collect::<std::collections::BTreeMap<_, _>>()[&an1]
            ),
            1.0
        );
        backend.apply(&[(
            crate::serialize::block3_key(0x0003),
            f32_value(0.0),
        )]);
        assert!(
            backend.device().inputs()[0].mute,
            "the individual mute survives the group"
        );
    }

    #[test]
    fn group_membership_and_flags_round_trip_through_the_typed_state() {
        use crate::groups::GroupKind;
        use crate::record::value_f32;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let members = group_members(&backend, Family::Playback, &[2, 3]);
        backend.set_group_members(GroupKind::Solo, 1, members);
        let global = group_members(&backend, Family::Input, &[0, 2]);
        for member in &global {
            backend.toggle_global_fader_member(*member);
        }
        backend.apply(&[(
            crate::serialize::block3_key(0x0008),
            crate::record::f32_value(1.0),
        )]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&restored.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x0008)]),
            1.0
        );
        let members = group_members(&restored, Family::Playback, &[2, 3]);
        assert!(members
            .iter()
            .all(|member| restored.groups.override_on(GroupKind::Solo, *member)));
        assert!(restored.groups.global_enabled());
        assert_eq!(restored.groups.global_members().len(), 2);
    }

    #[test]
    fn an_enabled_fader_group_moves_its_members_by_the_same_delta() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let mut members = group_members(&backend, Family::Input, &[0, 2]);
        for internal in [0, 2] {
            if let Some(id) = mixer_projection::output_id(backend.device(), profile, internal) {
                members.insert(id);
            }
        }
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split input 0/1");
        backend
            .device_mut()
            .set_input_pair_linked(1, false)
            .expect("split input 2/3");
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split output 0/1");
        backend
            .device_mut()
            .set_output_linked(1, false)
            .expect("split output 2/3");

        // Route both input sends and set both output faders before the group
        // is enabled.
        backend.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-20.0)),
            (cell_key(2, 2, 0, 0), f32_value(-20.0)),
        ]);
        backend.set_output_number(0, FieldId::OutputFaderLevel, -10.0);
        backend.set_output_number(2, FieldId::OutputFaderLevel, -10.0);
        // Form the group after the member levels are in place, as the
        // Groups card does.
        backend.set_group_members(GroupKind::Fader, 0, members);
        backend.apply(&[(crate::serialize::block3_key(0x000b), f32_value(1.0))]);

        // Move input 0 from -20 to -6: input 2 follows by +14 dB.
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        assert_eq!(backend.cell(0, 0, 2).level, -6.0);
        assert_eq!(backend.cell(0, 2, 2).level, -6.0);
        // The output row is a different family and does not move.
        assert!(
            (backend
                .output_number(0, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 10.0)
                .abs()
                < 0.01
        );

        // Move output 0 from -10 to -20: output 2 follows by -10 dB.
        backend.set_output_number(0, FieldId::OutputFaderLevel, -20.0);
        assert!(
            (backend
                .output_number(2, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );

        // The property-2 mask is the gang selector.  The block-3 flag is a
        // group status, not the stop condition; removing the membership
        // stops the fan-out.
        backend.set_group_members(GroupKind::Fader, 0, Default::default());
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-12.0))]);
        assert_eq!(backend.cell(0, 2, 2).level, -6.0);
    }

    #[test]
    fn the_global_fader_group_gangs_shift_clicked_members_in_one_row() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let input0 = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let input2 = mixer_projection::family_id(profile, Family::Input, 2).expect("input 2");
        let output0 = mixer_projection::output_id(backend.device(), profile, 0).expect("output 0");
        for pair in [0, 1] {
            backend
                .device_mut()
                .set_input_pair_linked(pair, false)
                .expect("split input pair");
            backend
                .device_mut()
                .set_output_linked(pair, false)
                .expect("split output pair");
        }
        backend.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-20.0)),
            (cell_key(2, 2, 0, 0), f32_value(-20.0)),
        ]);
        backend.set_output_number(0, FieldId::OutputFaderLevel, -10.0);

        // Shift-click the first member: the global F master lights up.
        assert!(backend.toggle_global_fader_member(input0));
        assert!(backend.groups.global_enabled());
        backend.toggle_global_fader_member(input2);
        backend.toggle_global_fader_member(output0);

        // Moving input 0 moves input 2 in the same row, not output 0.
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-6.0))]);
        assert_eq!(backend.cell(0, 2, 2).level, -6.0);
        assert!(
            (backend
                .output_number(0, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 10.0)
                .abs()
                < 0.01
        );

        // F off deletes the group: memberships are gone, the gang
        // stops, and F cannot be re-engaged until a shift-click
        // creates members again.
        assert!(!backend.set_global_fader_enabled(false));
        assert!(backend.groups.global_members().is_empty());
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-12.0))]);
        assert_eq!(backend.cell(0, 2, 2).level, -6.0);
        assert!(!backend.set_global_fader_enabled(true));

        backend.toggle_global_fader_member(input0);
        backend.toggle_global_fader_member(input2);
        backend.toggle_global_fader_member(output0);
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-18.0))]);
        assert_eq!(backend.cell(0, 2, 2).level, -12.0);
        backend.toggle_global_fader_member(input0);
        backend.toggle_global_fader_member(input2);
        backend.toggle_global_fader_member(output0);
        assert!(!backend.groups.global_enabled());
    }

    #[test]
    fn a_client_fader_property_sets_the_quick_group() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        // Display channel 0 is AN 1/2, display channel 2 is AN 3/4.
        let a = 2;
        let b = 4;
        for pair in [1, 2] {
            backend
                .device_mut()
                .set_output_linked(pair, false)
                .expect("split output pair");
        }
        backend.set_output_number(a, FieldId::OutputFaderLevel, -20.0);
        backend.set_output_number(b, FieldId::OutputFaderLevel, -30.0);
        let id_a = mixer_projection::output_id(backend.device(), profile, a).expect("output a");
        let id_b = mixer_projection::output_id(backend.device(), profile, b).expect("output b");

        // A client that is not in the group clears the bit; that must not
        // add the channel.
        backend.apply(&[(fader_key(0, 2), f32_value(0.0))]);
        assert!(!backend.groups.global_members().contains(&id_a));

        // One Shift+click per channel: fader property 2 bit 16 set.
        backend.apply(&[(fader_key(0, 2), f32_value(65536.0))]);
        backend.apply(&[(fader_key(2, 2), f32_value(65536.0))]);
        assert!(backend.groups.global_members().contains(&id_a));
        assert!(backend.groups.global_members().contains(&id_b));
        assert!(backend.groups.global_enabled());

        // Moving display channel 0 by +10 dB moves display channel 2.
        backend.apply(&[(fader_key(0, 0), f32_value(-10.0))]);
        assert!(
            (backend
                .output_number(b, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );

        // A second Shift+click removes the channel from the quick group.
        backend.apply(&[(fader_key(0, 2), f32_value(0.0))]);
        assert!(!backend.groups.global_members().contains(&id_a));
        backend.apply(&[(fader_key(0, 0), f32_value(-15.0))]);
        assert!(
            (backend
                .output_number(b, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn the_served_free_group_flag_matches_the_fader_mask() {
        use crate::record::{decode_records, value_f32};
        use crate::state_map::fader_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The UCX phones pair, display channel 6.
        let output = crate::mixer_model::ChannelId::new(Family::Output, 4, 0);
        backend.toggle_global_fader_member(output);
        assert!(backend.groups.global_enabled());
        assert!(backend.groups.global_members().contains(&output));

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob_with_session_id(1))
                .into_iter()
                .collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x000f)]),
            1.0
        );
        let mask = value_f32(&records[&fader_key(6, 2)]) as i64 as u32;
        assert_ne!(mask & crate::groups::FREE_FADER_BIT, 0);

        backend.set_global_fader_enabled(false);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob_with_session_id(1))
                .into_iter()
                .collect();
        assert_eq!(
            value_f32(&records[&crate::serialize::block3_key(0x000f)]),
            0.0
        );
        let mask = value_f32(&records[&fader_key(6, 2)]) as i64 as u32;
        assert_eq!(mask & crate::groups::FREE_FADER_BIT, 0);
    }

    #[test]
    fn a_client_current_submix_is_served_back() {
        use crate::record::{f32_value, value_f32};

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = [0x32, 0x00, 0x00, 0x50];
        backend.apply(&[(key, f32_value(18.0))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&key]),
            18.0,
            "the current submix was not served back"
        );
    }

    #[test]
    fn an_output_fader_click_selects_its_destination() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::fader_set_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Output channel 16 is the left channel of display pair 8, so its
        // destination is 2 + 2 * 8 = 18.
        backend.apply(&[(fader_set_key(18, 16, 2), f32_value(0.0))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&[0x32, 0x00, 0x00, 0x50]]),
            18.0,
            "the output fader click did not select destination 18"
        );
    }

    #[test]
    fn an_input_cell_property_does_not_select_a_submix() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[([0x32, 0x00, 0x00, 0x50], f32_value(4.0))]);
        // An input cell property-2 set carries its destination in the key,
        // but only an output fader click selects a submix.  The selection
        // stays at 4.
        backend.apply(&[(cell_key(0, 8, 2, 0), f32_value(0.0))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&[0x32, 0x00, 0x00, 0x50]]),
            4.0,
            "an input cell property changed the current submix"
        );
    }

    #[test]
    fn an_input_cell_group_mask_gangs_at_the_selected_destination() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for pair in [0, 1] {
            backend
                .device_mut()
                .set_input_pair_linked(pair, false)
                .expect("split input pair");
        }
        backend.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-20.0)),
            (cell_key(2, 2, 0, 0), f32_value(-30.0)),
            (cell_key(0, 2, 2, 0), f32_value(0x1000 as f32)),
            (cell_key(2, 2, 2, 0), f32_value(0x1000 as f32)),
        ]);
        // Stored-group fan-out requires the group enable leaf on.
        backend.apply(&[(crate::serialize::block3_key(0x0b), f32_value(1.0))]);
        backend.apply(&[(cell_key(0, 2, 0, 0), f32_value(-10.0))]);
        assert_eq!(backend.cell(0, 0, 2).level, -10.0);
        assert_eq!(backend.cell(0, 2, 2).level, -20.0);
    }

    #[test]
    fn a_client_fader_mask_sets_the_stored_fader_groups() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;
        use crate::state_map::fader_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let a = mixer_projection::output_id(backend.device(), profile, 2).expect("output a");
        let b = mixer_projection::output_id(backend.device(), profile, 4).expect("output b");

        // Display channel 0 joins Fader Group 1; display channel 2 joins
        // Group 2.  The property value is the full mask.
        backend.apply(&[(fader_key(0, 2), f32_value(0x1000 as f32))]);
        backend.apply(&[(fader_key(2, 2), f32_value(0x2000 as f32))]);
        assert!(backend.groups.members(GroupKind::Fader, 0).contains(&a));
        assert!(backend.groups.members(GroupKind::Fader, 1).contains(&b));

        // Clearing the mask removes only that membership.
        backend.apply(&[(fader_key(0, 2), f32_value(0.0))]);
        assert!(!backend.groups.members(GroupKind::Fader, 0).contains(&a));
        assert!(backend.groups.members(GroupKind::Fader, 1).contains(&b));
    }

    #[test]
    fn an_enabled_stored_fader_group_gangs_its_members() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::fader_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let a = 2;
        let b = 4;
        for pair in [1, 2] {
            backend
                .device_mut()
                .set_output_linked(pair, false)
                .expect("split output pair");
        }
        backend.set_output_number(a, FieldId::OutputFaderLevel, -20.0);
        backend.set_output_number(b, FieldId::OutputFaderLevel, -30.0);

        // Both display channels join Group 1, then the client enables it.
        backend.apply(&[
            (fader_key(0, 2), f32_value(0x1000 as f32)),
            (fader_key(2, 2), f32_value(0x1000 as f32)),
            (block3_key(0x000b), f32_value(1.0)),
        ]);

        // Moving display channel 0 by +10 dB moves display channel 2.
        backend.apply(&[(fader_key(0, 0), f32_value(-10.0))]);
        assert!(
            (backend
                .output_number(b, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn the_free_group_excludes_enabled_stored_group_members() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::fader_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for pair in [1, 2, 3] {
            backend
                .device_mut()
                .set_output_linked(pair, false)
                .expect("split output pair");
        }
        let a = 2;
        let b = 4;
        let c = 6;
        backend.set_output_number(a, FieldId::OutputFaderLevel, -20.0);
        backend.set_output_number(b, FieldId::OutputFaderLevel, -30.0);
        backend.set_output_number(c, FieldId::OutputFaderLevel, -40.0);
        backend.apply(&[
            (fader_key(0, 2), f32_value(0x11000 as f32)),
            (fader_key(2, 2), f32_value(0x11000 as f32)),
            (fader_key(4, 2), f32_value(0x10000 as f32)),
            (block3_key(0x000b), f32_value(1.0)),
        ]);

        // The free group cannot take a member of an enabled stored group.
        backend.apply(&[(fader_key(4, 0), f32_value(-30.0))]);
        assert!((backend.output_number(a, FieldId::OutputFaderLevel).unwrap() + 20.0).abs() < 0.01);
        assert!((backend.output_number(b, FieldId::OutputFaderLevel).unwrap() + 30.0).abs() < 0.01);

        // The stored group moves b, and the free group moves c.
        backend.apply(&[(fader_key(0, 0), f32_value(-10.0))]);
        assert!((backend.output_number(b, FieldId::OutputFaderLevel).unwrap() + 20.0).abs() < 0.01);
        assert!((backend.output_number(c, FieldId::OutputFaderLevel).unwrap() + 20.0).abs() < 0.01);
    }

    #[test]
    fn each_fader_property_bit_selects_its_own_group() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        use totalcontrol_core::RmeDevice as _;

        for group in 0..4 {
            let bit = 0x1000u32 << group;
            let other = 0x1000u32 << ((group + 1) % 4);
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            for pair in [1, 2, 3] {
                backend
                    .device_mut()
                    .set_output_linked(pair, false)
                    .expect("split output pair");
            }
            let a = 2;
            let b = 4;
            let c = 6;
            backend.set_output_number(a, FieldId::OutputFaderLevel, -20.0);
            backend.set_output_number(b, FieldId::OutputFaderLevel, -30.0);
            backend.set_output_number(c, FieldId::OutputFaderLevel, -40.0);
            backend.apply(&[
                (fader_key(0, 2), f32_value(bit as f32)),
                (fader_key(2, 2), f32_value(bit as f32)),
                (fader_key(4, 2), f32_value(other as f32)),
            ]);
            backend.apply(&[(
                crate::serialize::block3_key(0x0b + group as u16),
                f32_value(1.0),
            )]);

            backend.apply(&[(fader_key(0, 0), f32_value(-10.0))]);
            let level = |channel| {
                backend
                    .output_number(channel, FieldId::OutputFaderLevel)
                    .unwrap_or(0.0)
            };
            assert!(
                (level(b) + 20.0).abs() < 0.01,
                "group {group} bit {bit:#x} did not move its member"
            );
            assert!(
                (level(c) + 40.0).abs() < 0.01,
                "group {group} bit {bit:#x} moved another group"
            );
        }
    }

    #[test]
    fn a_cell_solo_bit_does_not_join_a_fader_group() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;
        use crate::state_map::cell_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(0x40 as f32))]);
        assert!(backend.groups.members(GroupKind::Fader, 0).is_empty());
        assert!(backend.groups.global_members().is_empty());
        let flags = backend.cell(0, 0, 2).flags.round() as u32;
        assert_ne!(flags & 0x40, 0, "the solo bit was not stored");
    }

    #[test]
    fn the_served_blob_carries_the_output_fader_group_mask() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;

        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        // The Remote sets fader property 2 for a group member.  The output
        // row must serve that mask back so the client colours and gangs it.
        backend.apply(&[(fader_key(2, 2), f32_value(0x2000 as f32))]);
        let records = decode_records(&backend.blob());
        let value = records
            .iter()
            .find(|(key, _)| *key == fader_key(2, 2))
            .map(|(_, value)| crate::record::value_f32(value))
            .expect("served fader property 2");
        assert_eq!(value.round() as u32 & 0x2000, 0x2000);
    }

    #[test]
    fn a_layout_store_sets_the_mask_and_recall_restores_the_hide_state() {
        use crate::record::f32_value;
        use crate::serialize::block5_key;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for pair in [0, 1] {
            backend
                .device_mut()
                .set_input_pair_linked(pair, false)
                .expect("split input pair");
        }
        let profile = mixer_profile::for_device(backend.device());
        let a = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let b = mixer_projection::family_id(profile, Family::Input, 2).expect("input 2");
        let hide_a = channel_key(0, 0, 0x0030, 0);
        let hide_b = channel_key(0, 2, 0x0030, 0);
        backend.apply(&[
            (hide_a, f32_value(1.0)),
            (hide_b, f32_value(1.0)),
            (block5_key(0x000e), f32_value(0.0)),
        ]);
        let mask = |backend: &CoreBackend<MockDevice>, id| {
            backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Reserved1))
                .and_then(|field| match field.value {
                    Value::Number(number) => Some(number as u32),
                    _ => None,
                })
                .unwrap_or(0)
        };
        assert_ne!(mask(&backend, a) & 1, 0, "input 0 missing Layout 1");
        assert_ne!(mask(&backend, b) & 1, 0, "input 2 missing Layout 1");

        backend.apply(&[
            (hide_a, f32_value(-1.0)),
            (hide_b, f32_value(-1.0)),
            (block5_key(0x000f), f32_value(0.0)),
        ]);
        for id in [a, b] {
            match backend.state.channels[&id].fields[&FieldId::HideState].value {
                Value::Number(number) => assert_eq!(number, 1.0),
                _ => panic!("hide state is not a number"),
            }
        }

        let data = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&data).expect("typed load");
        assert_ne!(mask(&restored, a) & 1, 0, "Layout 1 mask did not persist");
        match restored.state.channels[&a].fields[&FieldId::HideState].value {
            Value::Number(number) => assert_eq!(number, 1.0),
            _ => panic!("hide state did not persist"),
        }
    }

    #[test]
    fn layout_action_slots_are_one_based_for_store_and_zero_based_for_recall() {
        assert_eq!(store_layout_slot(1.0), Some(0));
        assert_eq!(store_layout_slot(6.0), Some(5));
        assert_eq!(store_layout_slot(0.0), None);
        assert_eq!(store_layout_slot(7.0), None);
        assert_eq!(recall_layout_slot(0.0), Some(0));
        assert_eq!(recall_layout_slot(5.0), Some(5));
        assert_eq!(recall_layout_slot(6.0), None);
    }

    #[test]
    fn total_reset_keeps_the_quick_group_and_clears_the_stored_groups() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;
        use crate::state_map::{cell_key, fader_key};

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let a = mixer_projection::output_id(backend.device(), profile, 2).expect("output a");
        let stored: std::collections::BTreeSet<_> = [a].into_iter().collect();
        backend.set_group_members(GroupKind::Fader, 0, stored.clone());
        backend.set_group_members(GroupKind::Mute, 0, stored.clone());
        backend.set_group_members(GroupKind::Solo, 0, stored);
        backend.set_group_flag(GroupKind::Fader, 0, true);
        assert!(backend.groups.flag(GroupKind::Fader, 0));

        backend.apply(&[
            (fader_key(0, 2), f32_value(0x11000 as f32)),
            (cell_key(0, 2, 2, 0), f32_value(0x11000 as f32)),
        ]);
        assert!(backend.groups.global_members().contains(&a));
        assert!(backend.groups.members(GroupKind::Fader, 0).contains(&a));

        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);
        assert!(backend.groups.members(GroupKind::Fader, 0).is_empty());
        assert!(backend.groups.members(GroupKind::Mute, 0).is_empty());
        assert!(backend.groups.members(GroupKind::Solo, 0).is_empty());
        assert!(!backend.groups.flag(GroupKind::Fader, 0));
        assert!(backend.groups.global_members().contains(&a));
        assert!(backend.groups.global_enabled());
        let mask = backend
            .state
            .channels
            .get(&a)
            .and_then(|channel| channel.fields.get(&FieldId::OutputFaderProperty))
            .map(|field| &field.value);
        assert_eq!(
            mask,
            Some(&Value::Number(65536.0)),
            "the served stored-group mask survived Total Reset"
        );
        let cell_bits = backend.cell(0, 0, 2).flags.round() as i64 as u32;
        assert_eq!(cell_bits & 0x1000, 0, "a cell kept a stored-group bit");
        assert_ne!(cell_bits & 0x10000, 0, "the cell lost the free-group bit");
    }

    #[test]
    fn a_monitor_path_projects_and_sets_the_assigned_output_level_and_mute() {
        use crate::mixer_model::{MonitorPath, PathId};
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(0);
        backend
            .device_mut()
            .set_output_linked(0, true)
            .expect("link output 0/1");
        backend.set_output_number(0, FieldId::OutputFaderLevel, -10.0);
        backend.set_output_number(1, FieldId::OutputFaderLevel, -10.0);
        backend.refresh_state();
        let path = PathId {
            kind: MonitorPath::Main,
            index: 0,
        };
        let monitor_level = |backend: &CoreBackend<MockDevice>| {
            match backend.state.monitor.paths[&path].fields[&FieldId::MonitorLevel].value {
                Value::Number(value) => value,
                _ => panic!("monitor level is not a number"),
            }
        };
        let monitor_mute = |backend: &CoreBackend<MockDevice>| {
            match backend.state.monitor.paths[&path].fields[&FieldId::MonitorMute].value {
                Value::Bool(value) => value,
                _ => panic!("monitor mute is not a bool"),
            }
        };
        assert!((monitor_level(&backend) + 10.0).abs() < 0.01);
        assert!(!monitor_mute(&backend));

        assert_eq!(
            backend.set_monitor_level(path, -20.0),
            WriteOutcome::Acked
        );
        assert!((monitor_level(&backend) + 20.0).abs() < 0.01);
        assert!(
            (backend
                .output_number(0, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );

        assert_eq!(
            backend.set_monitor_mute(path, true),
            WriteOutcome::Acked
        );
        assert!(monitor_mute(&backend));
        assert!(backend.output_bool(0, FieldId::Mute).unwrap_or(false));
        assert!(backend.output_bool(1, FieldId::Mute).unwrap_or(false));
    }

    #[test]
    fn a_block3_monitor_write_updates_the_model_immediately() {
        use crate::mixer_model::{MonitorPath, PathId};
        use crate::record::f32_value;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = crate::serialize::block3_key;
        backend.apply(&[(key(0x0010), f32_value(1.0))]);
        assert!(matches!(
            backend.state.monitor.global.fields[&FieldId::SpeakerBLink].value,
            Value::Bool(true)
        ));
        backend.apply(&[(key(0x001a), f32_value(1.0))]);
        assert!(matches!(
            backend.state.monitor.global.fields[&FieldId::DimEnabled].value,
            Value::Bool(true)
        ));
        backend.apply(&[(key(0x0022), f32_value(1.0))]);
        assert!(matches!(
            backend.state.monitor.global.fields[&FieldId::Mono].value,
            Value::Bool(true)
        ));
        backend.apply(&[(key(0x0020), f32_value(1.0))]);
        assert!(matches!(
            backend.state.monitor.global.fields[&FieldId::MuteFx].value,
            Value::Bool(true)
        ));
        backend.apply(&[(key(0x0019), f32_value(1.0))]);
        assert!(matches!(
            backend.state.monitor.global.fields[&FieldId::CueTo].value,
            Value::Number(value) if value == 1.0
        ));

        backend.apply(&[(key(0x0011), f32_value(0.0))]);
        let main_pair = backend.device().settings().main_out.unwrap_or(0);
        let path = PathId {
            kind: MonitorPath::Main,
            index: 0,
        };
        assert!(matches!(
            backend.state.monitor.paths[&path].fields[&FieldId::MonitorAssignment].value,
            Value::Number(value) if value == main_pair as f32
        ));
    }

    #[test]
    fn a_solo_group_fans_the_solo_flag_to_its_members() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;
        use crate::state_map::cell_key;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let members = group_members(&backend, Family::Input, &[0, 2]);
        backend.set_group_members(GroupKind::Solo, 0, members);
        backend.apply(&[(
            crate::serialize::block3_key(0x0007),
            f32_value(1.0),
        )]);

        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(64.0))]);
        assert_eq!(backend.cell(0, 0, 2).flags, 64.0);
        assert_eq!(backend.cell(0, 2, 2).flags, 64.0);

        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(0.0))]);
        assert_eq!(backend.cell(0, 0, 2).flags, 0.0);
        assert_eq!(backend.cell(0, 2, 2).flags, 0.0);

        backend.apply(&[(
            crate::serialize::block3_key(0x0007),
            f32_value(0.0),
        )]);
        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(64.0))]);
        assert_eq!(backend.cell(0, 0, 2).flags, 64.0);
        assert_eq!(backend.cell(0, 2, 2).flags, 0.0);
    }

    #[test]
    fn every_served_block3_key_has_odd_parity() {
        // The backend drops even-parity keys before they reach a law.
        // Every key the served state can carry into a write must pass.
        for property in 0..=0x41u16 {
            let key = crate::serialize::block3_key(property);
            assert!(
                key_has_odd_parity(&key),
                "block3_key({property:#x}) = {key:02x?} has even parity"
            );
        }
    }

    #[test]
    fn served_mute_masks_survive_solo_changes_and_mute_writes() {
        use crate::groups::GroupKind;
        use crate::record::{decode_records, f32_value};

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let mask_of = |backend: &CoreBackend<MockDevice>, source: u8, dest: u8| -> u32 {
            let records: std::collections::BTreeMap<_, _> =
                decode_records(&backend.blob()).into_iter().collect();
            let key = crate::state_map::cell_key(source, dest, 2, 0);
            records
                .get(&key)
                .map(|v| crate::record::value_f32(v) as i32 as u32)
                .unwrap_or(0)
        };
        backend.set_group_members(
            GroupKind::Mute,
            0,
            group_members(&backend, Family::Input, &[0, 2]),
        );
        backend.apply(&[(crate::serialize::block3_key(0x0003), f32_value(1.0))]);
        assert_ne!(mask_of(&backend, 2, 2) & 0x2, 0, "AN3 mute bit served");
        assert_ne!(mask_of(&backend, 0, 2) & 0x2, 0, "Mic1 mute bit served");

        // A solo membership change on the same slot must not touch
        // the mute membership or its served bits.
        backend.set_group_members(GroupKind::Solo, 0, Default::default());
        backend.apply(&[(crate::serialize::block3_key(0x0007), f32_value(0.0))]);
        backend.apply(&[(crate::serialize::block3_key(0x0007), f32_value(1.0))]);
        assert_ne!(
            mask_of(&backend, 2, 2) & 0x2,
            0,
            "AN3 mute bit survives a solo change"
        );

        // An individual mute write on Mic1 must not drop AN3's bit.
        backend.apply(&[(crate::state_map::channel_key(0, 0, 0x0002, 0), f32_value(1.0))]);
        assert_ne!(
            mask_of(&backend, 2, 2) & 0x2,
            0,
            "AN3 mute bit survives Mic1's mute write"
        );
        assert_ne!(
            mask_of(&backend, 0, 2) & 0x2,
            0,
            "Mic1 mute bit survives its own mute write"
        );

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let flag = records
            .get(&crate::serialize::block3_key(0x0003))
            .map(|v| crate::record::value_f32(v));
        assert_eq!(flag, Some(1.0), "M1 enable flag survives solo changes");
    }

    #[test]
    fn a_solo_flag_alone_writes_no_member_cell() {
        use crate::groups::GroupKind;
        use crate::record::f32_value;

        // A Group row flag or membership change does not write a solo
        // cell: the served individual solo bits are preserved exactly.
        // Solo fan-out happens only through the GroupSolo law on a
        // written member cell.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let members = group_members(&backend, Family::Input, &[0, 2]);
        backend.set_group_members(GroupKind::Solo, 0, members);
        let before: Vec<f32> = [0, 2]
            .iter()
            .map(|&i| backend.cell(0, i, 2).flags)
            .collect();
        backend.apply(&[(
            crate::serialize::block3_key(0x0007),
            f32_value(1.0),
        )]);
        assert!(backend.groups.flag(GroupKind::Solo, 0));
        let on: Vec<f32> = [0, 2].iter().map(|&i| backend.cell(0, i, 2).flags).collect();
        assert_eq!(on, before, "enabling the flag writes no solo cell");

        backend.apply(&[(
            crate::serialize::block3_key(0x0007),
            f32_value(0.0),
        )]);
        let off: Vec<f32> = [0, 2].iter().map(|&i| backend.cell(0, i, 2).flags).collect();
        assert_eq!(off, before, "disabling the flag writes no solo cell");
    }

    #[test]
    fn served_cell_masks_carry_mute_and_solo_membership_bits() {
        use crate::groups::GroupKind;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.set_group_members(
            GroupKind::Mute,
            0,
            group_members(&backend, Family::Output, &[0]),
        );
        backend.set_group_members(
            GroupKind::Solo,
            1,
            group_members(&backend, Family::Output, &[0]),
        );
        let records = decode_records(&backend.blob());
        let key = crate::state_map::fader_key(0, 2);
        let served = records
            .iter()
            .find(|(existing, _)| *existing == key)
            .map(|(_, value)| crate::record::value_f32(value) as i32 as u32)
            .expect("served cell mask record");
        assert_ne!(served & 0x2, 0, "mute group 1 bit served: {served:#x}");
        assert_ne!(served & 0x100, 0, "solo group 2 bit served: {served:#x}");
    }

    #[test]
    fn a_linked_output_pair_without_an_odd_row_is_not_refolded() {
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        backend.device_mut()
            .set_input_pair_linked(0, false)
            .expect("mono input");
        // The stored shape after a join: the even row remains, the odd row
        // is gone.  A non-zero pan must not read the absent row as a split
        // side and fold a phantom send.
        backend.set_cell(0, 0, 4, 4.7712, -0.2163, 0.0);
        backend.repair_linked_output_cells();
        let cell = backend.cell(0, 0, 4);
        assert!(
            (cell.level - 4.7712).abs() < 0.01,
            "level changed to {}",
            cell.level
        );
        assert!(!backend.cell(0, 0, 5).materialised);
    }

    #[test]
    fn a_split_shaped_linked_output_pair_is_folded_once() {
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        backend.device_mut()
            .set_input_pair_linked(0, false)
            .expect("mono input");
        // Store the split shape while the pair is still unlinked, then
        // link it: the two materialised rows are the input to the join law.
        backend.device_mut()
            .set_output_linked(2, false)
            .expect("unlink output pair");
        backend.set_cell(0, 0, 4, 0.0, -1.0, 0.0);
        backend.set_cell(0, 0, 5, 0.0, 1.0, 0.0);
        backend.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        backend.repair_linked_output_cells();
        let folded = backend.cell(0, 0, 4).level;
        assert!(
            (folded - 3.0103).abs() < 0.02,
            "folded level {folded}"
        );
        assert!(!backend.cell(0, 0, 5).materialised);
        backend.repair_linked_output_cells();
        let again = backend.cell(0, 0, 4).level;
        assert!((again - folded).abs() < 0.001, "second fold changed {again}");
    }

    #[test]
    fn an_over_range_cell_level_is_written_at_the_fader_maximum() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        backend.device_mut()
            .set_input_pair_linked(0, false)
            .expect("mono input");
        backend.load_state(&[(cell_key(0, 4, 0, 0), f32_value(6.9897))]);
        assert_eq!(backend.last_action_outcome, WriteOutcome::Acked);
        let cell = backend.cell(0, 0, 4);
        assert!(
            (cell.level - 6.0206).abs() < 0.01,
            "stored level {}",
            cell.level
        );
        let volume = backend
            .device
            .volume(ChannelId::Input(0), 2)
            .expect("volume");
        assert!((volume - 2.0).abs() < 0.001, "device volume {volume}");
    }

    #[test]
    fn a_typed_load_clamps_an_over_range_cell() {
        use totalcontrol_core::RmeDevice as _;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        source.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        source.device_mut()
            .set_input_pair_linked(0, false)
            .expect("mono input");
        source.set_cell(0, 0, 4, 6.9897, -0.2163, 0.0);
        let typed = source.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.device_mut()
            .set_output_linked(2, true)
            .expect("link output pair");
        restored.device_mut()
            .set_input_pair_linked(0, false)
            .expect("mono input");
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(restored.last_action_outcome, WriteOutcome::Acked);
        let cell = restored.cell(0, 0, 4);
        assert!(
            (cell.level - 6.0206).abs() < 0.01,
            "restored level {}",
            cell.level
        );
    }

    #[test]
    fn a_typed_load_uses_no_live_record_fallback() {
        use crate::record::{decode_records, f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        source.apply(&[(channel_key(2, 0, 0x0016, 0), f32_value(1.0))]);
        source.apply(&[(channel_key(2, 0, 0x0004, 0), f32_value(1.0))]);
        source.set_output_number(0, FieldId::OutputFaderLevel, -20.0);
        source.set_output_number(0, FieldId::OutputFaderBalance, 0.5);
        let typed = source.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert!(
            restored.typed_fallback_keys.is_empty(),
            "live fallbacks: {:02x?}",
            restored.typed_fallback_keys
        );
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&restored.blob()).into_iter().collect();
        assert_eq!(
            value_f32(&records[&channel_key(2, 0, 0x0016, 0)]),
            1.0
        );
        assert_eq!(
            value_f32(&records[&channel_key(2, 0, 0x0004, 0)]),
            1.0
        );
        assert!(
            (restored
                .output_number(0, FieldId::OutputFaderLevel)
                .unwrap_or(0.0)
                + 20.0)
                .abs()
                < 0.01
        );
        assert!(
            (restored
                .output_number(0, FieldId::OutputFaderBalance)
                .unwrap_or(0.0)
                - 0.5)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn disjoint_reset_opcodes_commute() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let reset = [0x05, 0x00, 0x00, 0xd0];
        let run = |codes: &[i64]| {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            backend.apply(&[(reset, f32_value(5002.0))]);
            for code in codes {
                backend.apply(&[(reset, f32_value(*code as f32))]);
            }
            crate::serialize::serialize(backend.device())
        };
        assert_eq!(run(&[4000, 1000]), run(&[1000, 4000]));
        assert_eq!(run(&[4, 7]), run(&[7, 4]));
    }

    #[test]
    fn set_all_channels_mono_links_nothing() {
        use crate::record::f32_value;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let reset = [0x05, 0x00, 0x00, 0xd0];
        backend.apply(&[(reset, f32_value(4.0))]);
        for pair in 0..(backend.device().inputs().len() + 1) / 2 {
            assert!(!backend.device().input_pair_linked(pair), "input {pair}");
        }
        backend.apply(&[(reset, f32_value(5.0))]);
        for pair in 0..(backend.device().inputs().len() + 1) / 2 {
            assert!(backend.device().input_pair_linked(pair), "input {pair}");
        }
    }

    #[test]
    fn an_input_label_write_is_owned_and_round_trips() {
        use crate::record::value_text;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let chunks: [[u8; 4]; 4] = [*b"Voca", *b"l\0\0\0", [0; 4], [0; 4]];
        let mut changed = Vec::new();
        for (chunk, value) in chunks.iter().enumerate() {
            let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
            changed.extend(backend.apply(&[(key, *value)]));
        }
        assert!(!changed.is_empty());
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        assert_eq!(
            backend.state.channels[&id].fields[&FieldId::Label].value,
            Value::Text("Vocal".into())
        );
        let served = served_records(&backend.blob());
        let name: String = chunks
            .iter()
            .enumerate()
            .map(|(chunk, _)| {
                let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
                value_text(&served[&key])
            })
            .collect();
        assert_eq!(name, "Vocal");

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let served = served_records(&restored.blob());
        let name: String = (0..4)
            .map(|chunk| {
                let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
                value_text(&served[&key])
            })
            .collect();
        assert_eq!(name, "Vocal");
    }

    #[test]
    fn an_input_record_enable_is_refused_without_record_arm() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let key = channel_key(0, 0, 0x000f, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
        assert!(!backend.device().inputs()[0].record);
        assert_eq!(
            served_records(&backend.blob()).get(&key),
            Some(&f32_value(0.0))
        );
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_trim() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().inputs_mut()[0].trim = -6.0;
        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(restored.device().inputs()[0].trim, -6.0);
    }

    #[test]
    fn a_mute_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0002, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        assert!(backend.device().inputs()[0].mute);
    }

    #[test]
    fn a_record_enable_is_refused_on_a_unit_without_record_arm() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let key = channel_key(0, 0, 0x000f, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
        assert!(!backend.device().inputs()[0].record);
        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(0.0)));
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_record() {
        use totalcontrol_core::RmeDevice as _;
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();

        // The unit still holds record enable on; the saved state has it off.
        // A load must write the saved value instead of trusting the stale
        // device model cache.
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored
            .device_mut()
            .set_input_record(0, true)
            .expect("stale record");
        restored.load_live_state(&typed).expect("typed load");
        assert!(!restored.device().inputs()[0].record);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn the_input_mute_state_and_served_record_agree() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0002, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(1.0)));
    }

    #[test]
    fn a_no_op_input_mute_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0002, 0);
        let first = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(first.len(), 1);
        let sequence = backend.sequence;
        let second = backend.apply(&[(key, f32_value(1.0))]);
        assert!(second.is_empty(), "a no-op mute emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op mute rebuilt the state");
    }

    #[test]
    fn a_device_originated_input_mute_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0].mute = true;
        let key = channel_key(0, 0, 0x0002, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(1.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_timed_out_input_mute_is_not_in_sync() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        backend.reconcile_channel_bool(id, FieldId::Mute, true, WriteOutcome::TimedOut, Some(false));
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(false));
        assert_eq!(field.meta.sync, Sync::Divergent);
    }

    #[test]
    fn a_rejected_input_mute_does_not_become_in_sync() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        backend.reconcile_channel_bool(id, FieldId::Mute, true, WriteOutcome::Rejected, Some(true));
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::Divergent);
    }

    #[test]
    fn a_phase_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0007, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        assert!(backend.device().inputs()[0].phase);
    }

    #[test]
    fn the_input_phase_state_and_served_record_agree() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0007, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model phase");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(1.0)));
    }

    #[test]
    fn a_no_op_input_phase_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0007, 0);
        let first = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(first.len(), 1);
        let sequence = backend.sequence;
        let second = backend.apply(&[(key, f32_value(1.0))]);
        assert!(second.is_empty(), "a no-op phase emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op phase rebuilt the state");
    }

    #[test]
    fn a_device_originated_input_phase_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0].phase = true;
        let key = channel_key(0, 0, 0x0007, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(1.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model phase");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_timed_out_input_phase_is_not_in_sync() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        backend.reconcile_channel_bool(id, FieldId::Phase, true, WriteOutcome::TimedOut, Some(false));
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phase))
            .expect("model phase");
        assert_eq!(field.value, Value::Bool(false));
        assert_eq!(field.meta.sync, Sync::Divergent);
    }

    fn input_bool_of(backend: &CoreBackend<MockDevice>, index: usize, field: FieldId) -> bool {
        let channel = &backend.device().inputs()[index];
        match field {
            FieldId::Mute => channel.mute,
            FieldId::Phase => channel.phase,
            FieldId::Phantom => channel.phantom,
            FieldId::Instrument => channel.instrument,
            FieldId::AutoSet => channel.autoset,
            FieldId::Pad => channel.pad,
            _ => panic!("not an input boolean"),
        }
    }

    #[test]
    fn the_input_switch_records_reach_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let cases = [
            (0x000d, FieldId::Phantom, 0usize),
            (0x000e, FieldId::Instrument, 2usize),
            (0x0010, FieldId::AutoSet, 0usize),
        ];
        for (property, field, index) in cases {
            let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
            backend.refresh_state();
            let before = input_bool_of(&backend, index, field);
            let target = !before;
            let key = channel_key(0, index as u8, property, 0);
            let value = f32_value(if target { 1.0 } else { 0.0 });
            let changed = backend.apply(&[(key, value)]);
            assert_eq!(changed, vec![(key, value)], "{field:?}");
            assert_eq!(input_bool_of(&backend, index, field), target, "{field:?}");

            let profile = mixer_profile::for_device(backend.device());
            let id = mixer_projection::family_id(profile, Family::Input, index)
                .expect("input id");
            let model = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&field))
                .expect("model field");
            assert_eq!(model.value, Value::Bool(target), "{field:?}");
            assert_eq!(model.meta.sync, Sync::InSync, "{field:?}");
        }
    }

    #[test]
    fn the_ucx_pad_record_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0014, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
        assert!(!backend.device().inputs()[0].pad);
    }

    #[test]
    fn a_device_originated_input_phantom_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.device().inputs()[0].phantom;
        backend.device_mut().inputs_mut()[0].phantom = !before;
        let key = channel_key(0, 0, 0x000d, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(if before { 0.0 } else { 1.0 }))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Phantom))
            .expect("model phantom");
        assert_eq!(model.value, Value::Bool(!before));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_switches() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, field, index) in [
            (0x000d, FieldId::Phantom, 0usize),
            (0x000e, FieldId::Instrument, 2usize),
            (0x0010, FieldId::AutoSet, 0usize),
        ] {
            let target = !input_bool_of(&backend, index, field);
            let key = channel_key(0, index as u8, property, 0);
            backend.apply(&[(key, f32_value(if target { 1.0 } else { 0.0 }))]);
        }

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_width_record_reaches_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0009, 0);
        let changed = backend.apply(&[(key, f32_value(0.5))]);
        assert!(changed.contains(&(key, f32_value(0.5))));
        assert_eq!(backend.device().inputs()[0].width, 0.5);
        assert_eq!(backend.device().inputs()[1].width, 0.5);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Width))
            .expect("model width");
        assert_eq!(model.value, Value::Number(0.5));
        assert_eq!(model.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(0.5)));
    }

    #[test]
    fn a_width_on_a_linked_input_pair_updates_both_model_channels() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        assert!(backend.device().input_pair_linked(1));
        let key = channel_key(0, 2, 0x0009, 0);
        let changed = backend.apply(&[(key, f32_value(0.5))]);
        assert_eq!(changed, vec![(key, f32_value(0.5))]);
        assert_eq!(backend.device().inputs()[2].width, 0.5);
        assert_eq!(backend.device().inputs()[3].width, 0.5);
        let profile = mixer_profile::for_device(backend.device());
        for index in [2, 3] {
            let id = mixer_projection::family_id(profile, Family::Input, index)
                .expect("input");
            let width = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Width))
                .expect("model width");
            assert_eq!(width.value, Value::Number(0.5), "input {index}");
            assert_eq!(width.meta.sync, Sync::InSync, "input {index}");
        }
    }

    #[test]
    fn width_is_stored_per_channel_on_each_unlinked_input_pair() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        // Width is stored per channel with no pair-state gate (verified
        // on the UC for split pair members).
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        for pair in 0..9 {
            backend
                .device_mut()
                .set_input_pair_linked(pair, false)
                .expect("split pair");
            backend.refresh_state();
            let key = channel_key(0, (pair * 2) as u8, 0x0009, 0);
            backend.apply(&[(key, f32_value(0.5))]);
            assert_eq!(
                backend.device().inputs()[pair * 2].width,
                0.5,
                "pair {pair}"
            );
        }
    }

    #[test]
    fn a_width_record_on_a_split_pair_is_stored_per_channel() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split pair 0");
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0009, 0);
        let changed = backend.apply(&[(key, f32_value(0.5))]);
        assert!(changed.contains(&(key, f32_value(0.5))));
        assert_eq!(backend.device().inputs()[0].width, 0.5);
    }

    #[test]
    fn a_width_record_clamps_to_the_pair_range() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0009, 0);
        let first = backend.apply(&[(key, f32_value(0.5))]);
        assert_eq!(first.len(), 1);
        let changed = backend.apply(&[(key, f32_value(2.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        assert_eq!(backend.device().inputs()[0].width, 1.0);
    }

    #[test]
    fn a_no_op_width_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0009, 0);
        let first = backend.apply(&[(key, f32_value(0.5))]);
        assert_eq!(first.len(), 1);
        let sequence = backend.sequence;
        let second = backend.apply(&[(key, f32_value(0.5))]);
        assert!(second.is_empty(), "a no-op width emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op width rebuilt the state");
    }

    #[test]
    fn a_device_originated_width_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.device().inputs()[0].width;
        let target = if before >= 0.5 { 0.0 } else { 0.5 };
        backend.device_mut().inputs_mut()[0].width = target;
        let key = channel_key(0, 0, 0x0009, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(target))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Width))
            .expect("model width");
        assert_eq!(model.value, Value::Number(target));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_width() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0009, 0);
        backend.apply(&[(key, f32_value(0.25))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(restored.device().inputs()[0].width, 0.25);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn an_input_cell_write_owns_the_model_leaf() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 2, 0, 0);
        let changed = backend.apply(&[(key, f32_value(-6.0))]);
        assert!(!changed.is_empty());

        let profile = mixer_profile::for_device(backend.device());
        let source = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let destination = Destination::Output(profile.output_display_order[0]);
        let cell = backend
            .state
            .cells
            .get(&(Source::Channel(source), destination))
            .expect("model input cell");
        assert_eq!(cell.level.value, Value::Number(-6.0));
        assert_eq!(cell.level.meta.sync, Sync::InSync);
        assert_eq!(served_records(&backend.blob()).get(&key), Some(&f32_value(-6.0)));
    }

    #[test]
    fn an_input_cell_no_op_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 2, 0, 0);
        let first = backend.apply(&[(key, f32_value(-6.0))]);
        assert!(!first.is_empty());
        let sequence = backend.sequence;
        let second = backend.apply(&[(key, f32_value(-6.0))]);
        assert!(second.is_empty(), "a no-op cell emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op cell rebuilt the state");
    }

    #[test]
    fn a_typed_cell_load_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 2, 0, 0);
        backend.apply(&[(key, f32_value(-12.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let outputs = restored.device().output_display_order();
        let pair = outputs[0];
        let volume = restored
            .device()
            .volume(ChannelId::Input(0), pair)
            .expect("device volume");
        assert!(
            (volume - db_to_linear(-12.0)).abs() < 0.01,
            "device input 0 pair {pair} volume {volume}"
        );
    }

    #[test]
    fn a_typed_live_state_round_trips_an_input_cell() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 2, 0, 0);
        backend.apply(&[(key, f32_value(-12.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            served_records(&restored.blob()).get(&key),
            Some(&f32_value(-12.0))
        );
    }

    #[test]
    fn an_input_link_write_owns_the_model_link_and_cells() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let even = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let odd = mixer_projection::family_id(profile, Family::Input, 1).expect("input 1");
        let link = channel_key(0, 0, 0x0000, 0);

        let changed = backend.apply(&[(link, f32_value(0.0))]);
        assert!(!changed.is_empty());
        for id in [even, odd] {
            let field = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Link))
                .expect("model link");
            assert_eq!(field.value, Value::Bool(false));
            assert_eq!(field.meta.sync, Sync::InSync);
        }
        let served = served_records(&backend.blob());
        assert_eq!(served.get(&link), Some(&f32_value(0.0)));
        assert_eq!(
            served.get(&channel_key(0, 1, 0x0000, 0)),
            Some(&f32_value(0.0))
        );

        backend.apply(&[(link, f32_value(1.0))]);
        for id in [even, odd] {
            let field = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Link))
                .expect("model link");
            assert_eq!(field.value, Value::Bool(true));
        }
        let served = served_records(&backend.blob());
        assert_eq!(served.get(&link), Some(&f32_value(1.0)));
        assert_eq!(served.get(&channel_key(0, 1, 0x0000, 0)), None);
    }

    #[test]
    fn a_playback_link_write_owns_the_model_link() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let even = mixer_projection::family_id(profile, Family::Playback, 0)
            .expect("playback 0");
        let odd = mixer_projection::family_id(profile, Family::Playback, 1)
            .expect("playback 1");
        let link = channel_key(1, 0, 0x0000, 0);

        backend.apply(&[(link, f32_value(0.0))]);
        for id in [even, odd] {
            let field = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Link))
                .expect("model link");
            assert_eq!(field.value, Value::Bool(false));
            assert_eq!(field.meta.sync, Sync::InSync);
        }
        let served = served_records(&backend.blob());
        assert_eq!(served.get(&link), Some(&f32_value(0.0)));
        assert_eq!(
            served.get(&channel_key(1, 1, 0x0000, 0)),
            Some(&f32_value(0.0))
        );
    }

    #[test]
    fn an_output_link_write_owns_the_model_link() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let even = mixer_projection::output_id(backend.device(), profile, 2)
            .expect("output 2");
        let odd = mixer_projection::output_id(backend.device(), profile, 3)
            .expect("output 3");
        let wire = display_channel(backend.device(), 1);
        let link = channel_key(2, wire as u8, 0x0000, 0);

        backend.apply(&[(link, f32_value(0.0))]);
        for id in [even, odd] {
            let field = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(&FieldId::Link))
                .expect("model link");
            assert_eq!(field.value, Value::Bool(false));
            assert_eq!(field.meta.sync, Sync::InSync);
        }
        let served = served_records(&backend.blob());
        assert_eq!(served.get(&link), Some(&f32_value(0.0)));
    }

    #[test]
    fn an_input_link_no_op_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let link = channel_key(0, 0, 0x0000, 0);
        let first = backend.apply(&[(link, f32_value(0.0))]);
        assert!(!first.is_empty());
        let sequence = backend.sequence;
        let second = backend.apply(&[(link, f32_value(0.0))]);
        assert!(second.is_empty(), "a no-op link emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op link rebuilt the state");
    }

    #[test]
    fn an_input_pfl_write_owns_the_model_field() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let key = channel_key(0, 0, 0x000a, 0);

        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(!changed.is_empty());
        assert!(backend.device().inputs()[0].pfl);
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Pfl))
            .expect("model PFL");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.authority, Authority::Host);
        assert_eq!(field.meta.sync, Sync::InSync);
        assert_eq!(
            served_records(&backend.blob()).get(&key),
            Some(&f32_value(1.0))
        );

        backend.apply(&[(key, f32_value(0.0))]);
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Pfl))
            .expect("model PFL");
        assert_eq!(field.value, Value::Bool(false));
        assert_eq!(
            served_records(&backend.blob()).get(&key),
            Some(&f32_value(0.0))
        );
    }

    #[test]
    fn the_cue_target_code_selects_the_assigned_monitor_pair() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let served = |backend: &CoreBackend<MockDevice>, property| {
            served_records(&backend.blob()).get(&block3_key(property)).copied()
        };

        // Code 0 is the Main Out assignment, not display pair 0.
        backend.apply(&[(block3_key(0x0011), f32_value(0.0))]);
        backend.apply(&[(block3_key(0x0019), f32_value(0.0))]);
        // UCX output order: display AN1/2 is internal pair 1.
        assert_eq!(backend.device().settings().cue_target_pair, Some(1));
        assert_eq!(served(&backend, 0x0019), Some(f32_value(0.0)));

        // Moving Main Out moves target code 0 with it; the record stays 0.
        backend.apply(&[(block3_key(0x0011), f32_value(6.0))]);
        // Display Phones 7/8 is internal pair 0.
        assert_eq!(backend.device().settings().cue_target_pair, Some(0));
        assert_eq!(served(&backend, 0x0019), Some(f32_value(0.0)));

        // Code 1 is the Phones 1 assignment.
        backend.apply(&[(block3_key(0x0013), f32_value(2.0))]);
        backend.apply(&[(block3_key(0x0019), f32_value(1.0))]);
        // Display AN3/4 is internal pair 2.
        assert_eq!(backend.device().settings().cue_target_pair, Some(2));
        assert_eq!(served(&backend, 0x0019), Some(f32_value(1.0)));
        assert_eq!(served(&backend, 0x0013), Some(f32_value(2.0)));

        // Code 2 is the Phones 2 assignment, not display pair 2.
        backend.apply(&[(block3_key(0x0014), f32_value(4.0))]);
        backend.apply(&[(block3_key(0x0019), f32_value(2.0))]);
        // Display AN5/6 is internal pair 3.
        assert_eq!(backend.device().settings().cue_target_pair, Some(3));
        assert_eq!(served(&backend, 0x0019), Some(f32_value(2.0)));
    }

    #[test]
    fn the_cue_target_record_outside_the_switch_range_is_rejected() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0019), f32_value(1.0))]);
        let before = backend.device().settings().cue_target_pair;
        backend.apply(&[(block3_key(0x0019), f32_value(5.0))]);
        assert_eq!(backend.device().settings().cue_target_pair, before);
        assert_eq!(backend.device().settings().cue_target, Some(1));
    }

    #[test]
    fn a_pfl_record_does_not_flag_another_input() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        // The pair mirror is a separate law; this test is the single-channel
        // PFL scope, so start from a split pair.
        backend.apply(&[(channel_key(0, 0, 0x0000, 0), f32_value(0.0))]);
        backend.apply(&[(channel_key(0, 0, 0x000a, 0), f32_value(1.0))]);
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).flags as i64 & 0x40,
            0
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 1, 2).flags as i64 & 0x40,
            0
        );
    }

    #[test]
    fn a_destination_solo_flags_only_its_destination() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The solo bit is stored per cell by the cell store.  A later
        // refresh (for example from an unrelated PFL write) must neither
        // flag other destinations nor clear the stored bit.
        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(64.0))]);
        backend.refresh_solo_cell_flags();
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).flags as i64 & 0x40,
            0
        );
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 4).flags as i64 & 0x40,
            0
        );
    }

    #[test]
    fn an_exclusive_pfl_clears_the_previous_pair() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        backend.apply(&[(block3_key(0x0041), f32_value(1.0))]);
        backend.apply(&[(channel_key(0, 0, 0x000a, 0), f32_value(1.0))]);
        backend.apply(&[(channel_key(0, 2, 0x000a, 0), f32_value(1.0))]);

        assert!(!backend.device().inputs()[0].pfl);
        assert!(backend.device().inputs()[2].pfl);
        assert_eq!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).flags as i64 & 0x40,
            0
        );
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 2, 2).flags as i64 & 0x40,
            0
        );
        let profile = mixer_profile::for_device(backend.device());
        let first = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let second = mixer_projection::family_id(profile, Family::Input, 2).expect("input 2");
        assert_eq!(
            backend.state.channels[&first].fields[&FieldId::Pfl].value,
            Value::Bool(false)
        );
        assert_eq!(
            backend.state.channels[&second].fields[&FieldId::Pfl].value,
            Value::Bool(true)
        );
    }

    #[test]
    fn an_exclusive_pfl_covers_inputs_and_playbacks() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        backend.apply(&[(block3_key(0x0041), f32_value(1.0))]);
        backend.apply(&[(channel_key(0, 0, 0x000a, 0), f32_value(1.0))]);
        backend.apply(&[(channel_key(1, 0, 0x000a, 0), f32_value(1.0))]);

        assert!(!backend.device().inputs()[0].pfl);
        assert!(backend.device().playbacks()[0].pfl);
        assert!(!backend.device().solo(ChannelId::Input(0)).unwrap());
        assert!(!backend.device().solo(ChannelId::Playback(0)).unwrap());
    }

    #[test]
    fn several_pfl_controls_stay_active_without_exclusive() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        backend.apply(&[(block3_key(0x0041), f32_value(0.0))]);
        backend.apply(&[(channel_key(0, 0, 0x000a, 0), f32_value(1.0))]);
        backend.apply(&[(channel_key(1, 0, 0x000a, 0), f32_value(1.0))]);

        assert!(backend.device().inputs()[0].pfl);
        assert!(backend.device().playbacks()[0].pfl);
    }

    #[test]
    fn an_exclusive_solo_write_does_not_clear_other_sources() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::{cell_key, channel_key};
        // Wire cell-flag writes never clear other solos, even with
        // Exclusive and PFL Mode on (verified on the UC).
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0041), f32_value(1.0))]);
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        backend.apply(&[(channel_key(0, 0, 0x000a, 0), f32_value(1.0))]);
        backend.apply(&[(cell_key(0, 2, 2, 0), f32_value(0x40 as f32))]);
        backend.apply(&[(cell_key(2, 2, 2, 0), f32_value(0x40 as f32))]);

        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 0, 2).flags as i64 & 0x40,
            0
        );
        assert_ne!(
            backend.cell(serialize::BLOCK_SOURCE_INPUT, 2, 2).flags as i64 & 0x40,
            0
        );
        assert!(backend.device().inputs()[0].pfl);
    }

    #[test]
    fn a_typed_live_state_round_trips_a_playback_cell() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = cell_key(0, 10, 0, 1);
        backend.apply(&[(key, f32_value(-12.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            served_records(&restored.blob()).get(&key),
            Some(&f32_value(-12.0))
        );
    }

    #[test]
    fn a_typed_link_load_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(2, false)
            .expect("split");
        backend.apply(&[(channel_key(0, 4, 0x0000, 0), f32_value(1.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored
            .device_mut()
            .set_input_pair_linked(2, false)
            .expect("split");
        restored.load_live_state(&typed).expect("typed load");
        assert!(
            restored.device().input_pair_linked(2),
            "the saved input link did not reach the device"
        );
    }

    #[test]
    fn an_output_link_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split phones");
        let key = channel_key(2, 6, 0x0000, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        assert!(
            backend.device().output_linked(0),
            "the output link record did not reach the device"
        );
    }

    #[test]
    fn a_saved_link_follows_a_device_change() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_output_linked(0, false)
            .expect("split phones");
        let typed = backend.persist_live_state();
        let parsed = crate::live_state::parse(&typed).expect("parse");
        let host = parsed.host.expect("host");
        let leaf = host
            .link_leaves
            .iter()
            .find(|leaf| leaf.block == 2 && leaf.channel == 0)
            .expect("output leaf");
        assert!(!leaf.joined, "the saved leaf kept the stale join");

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::output_id(backend.device(), profile, 0)
            .expect("phones id");
        let mixer = parsed.mixer.expect("mixer");
        let link = mixer
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Link))
            .expect("model link");
        assert_eq!(link.value, Value::Bool(false));
    }

    #[test]
    fn a_saved_phones_link_restores_the_unit_to_stereo() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let order = backend.device().output_display_order();
        // Internal pair 0 is the phones pair; its display position is 3.
        let display = internal_to_display(&order, 0);
        assert_eq!(display, 3);
        let key = channel_key(2, (display * 2) as u8, 0x0000, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored
            .device_mut()
            .set_output_linked(0, false)
            .expect("split phones");
        restored.load_live_state(&typed).expect("typed load");
        assert!(
            restored.device().output_linked(0),
            "the saved phones link did not restore the pair to stereo"
        );
    }

    #[test]
    fn a_typed_live_state_round_trips_an_input_link() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let link = channel_key(0, 0, 0x0000, 0);
        backend.apply(&[(link, f32_value(0.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert!(!restored.device().input_pair_linked(0));
        assert_eq!(
            served_records(&restored.blob()).get(&link),
            Some(&f32_value(0.0))
        );
    }

    #[test]
    fn a_gain_record_reaches_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0005, 0);
        let changed = backend.apply(&[(key, f32_value(21.0))]);
        assert_eq!(changed, vec![(key, f32_value(21.0))]);
        assert_eq!(backend.device().inputs()[0].gain, Some(21));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::PreampGain))
            .expect("model gain");
        assert_eq!(model.value, Value::Number(21.0));
        assert_eq!(model.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(21.0)));
    }

    #[test]
    fn a_gain_record_clamps_to_the_profile_bound() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0005, 0);
        backend.apply(&[(key, f32_value(21.0))]);

        let changed = backend.apply(&[(key, f32_value(100.0))]);
        assert_eq!(changed, vec![(key, f32_value(65.0))]);
        assert_eq!(backend.device().inputs()[0].gain, Some(65));

        let changed = backend.apply(&[(key, f32_value(-5.0))]);
        assert_eq!(changed, vec![(key, f32_value(0.0))]);
        assert_eq!(backend.device().inputs()[0].gain, Some(0));
    }

    #[test]
    fn a_gain_record_rounds_to_the_device_step() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0005, 0);
        let changed = backend.apply(&[(key, f32_value(21.4))]);
        assert_eq!(changed, vec![(key, f32_value(21.0))]);
        assert_eq!(backend.device().inputs()[0].gain, Some(21));
    }

    #[test]
    fn a_gain_record_on_a_channel_without_a_preamp_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let before = backend.device().inputs()[4].gain;
        let key = channel_key(0, 4, 0x0005, 0);
        let changed = backend.apply(&[(key, f32_value(10.0))]);
        assert!(changed.is_empty());
        assert_eq!(backend.device().inputs()[4].gain, before);
    }

    #[test]
    fn a_device_originated_gain_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0].gain = Some(30);
        let key = channel_key(0, 0, 0x0005, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(30.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::PreampGain))
            .expect("model gain");
        assert_eq!(model.value, Value::Number(30.0));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_gain() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0005, 0);
        backend.apply(&[(key, f32_value(21.0))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(restored.device().inputs()[0].gain, Some(21));
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_reference_level_record_reaches_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::channel::InputLevel;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 2, 0x0004, 0);
        let changed = backend.apply(&[(key, f32_value(0.0))]);
        assert_eq!(changed, vec![(key, f32_value(0.0))]);
        assert_eq!(
            backend.device().inputs()[2].level,
            Some(InputLevel::Minus10dBV)
        );

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 2).expect("input 2");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::ReferenceLevel))
            .expect("model reference level");
        assert_eq!(model.value, Value::Number(0.0));
        assert_eq!(model.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(0.0)));
    }

    #[test]
    fn a_batched_load_keeps_a_cell_through_a_playback_field_write() {
        use crate::record::f32_value;
        use crate::state_map::{cell_key, channel_key};
        // Destination 8 is the assigned Main Out row.  A playback field
        // record is applied after the cell records in load order.  Its
        // derived reconcile must not read the device before the queued cell
        // plan runs.
        let cell = cell_key(0, 8, 0, 1);
        let phase = channel_key(1, 0, 0x0007, 0);
        let records = vec![(cell, f32_value(0.0)), (phase, f32_value(0.0))];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.load_state(&records);
        let served = served_records(&backend.blob());
        assert_eq!(served.get(&cell).copied(), Some(f32_value(0.0)));
    }

    #[test]
    fn a_reference_level_record_is_model_owned_without_a_level_switch() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        // The UCX serves the reference-level leaf on every input.  A channel
        // with no physical switch stores the model value; only the physical
        // `level` stays `None`.
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let before = backend.device().inputs()[0].level;
        let key = channel_key(0, 0, 0x0004, 0);
        let changed = backend.apply(&[(key, f32_value(0.0))]);
        assert_eq!(changed, vec![(key, f32_value(0.0))]);
        assert_eq!(backend.device().inputs()[0].level, before);
        assert_eq!(backend.device().inputs()[0].ref_level, 0);
        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(0.0)));
    }

    #[test]
    fn a_reference_level_record_rejects_an_unknown_code() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 2, 0x0004, 0);
        let changed = backend.apply(&[(key, f32_value(7.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_reference_level_record_on_the_uc_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 2, 0x0004, 0);
        let changed = backend.apply(&[(key, f32_value(0.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_typed_live_state_round_trips_the_reference_level() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 2, 0x0004, 0);
        backend.apply(&[(key, f32_value(0.0))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            restored.device().inputs()[2].level,
            Some(totalcontrol_core::channel::InputLevel::Minus10dBV)
        );
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn an_fx_send_record_reaches_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x000b, 0);
        let changed = backend.apply(&[(key, f32_value(-6.0))]);
        assert_eq!(changed, vec![(key, f32_value(-6.0))]);
        assert_eq!(backend.device().inputs()[0].fx_send_db, -6.0);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::FxSend))
            .expect("model FX send");
        assert_eq!(model.value, Value::Number(-6.0));
        assert_eq!(model.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(-6.0)));
    }

    #[test]
    fn an_fx_send_record_clamps_to_the_device_range() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x000b, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let changed = backend.apply(&[(key, f32_value(-100.0))]);
        assert_eq!(changed, vec![(key, f32_value(-65.0))]);
        assert_eq!(backend.device().inputs()[0].fx_send_db, -65.0);

        let changed = backend.apply(&[(key, f32_value(10.0))]);
        assert_eq!(changed, vec![(key, f32_value(0.0))]);
        assert_eq!(backend.device().inputs()[0].fx_send_db, 0.0);
    }

    #[test]
    fn an_fx_send_off_sentinel_round_trips() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x000b, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let changed = backend.apply(&[(key, f32_value(-300.0))]);
        assert_eq!(changed, vec![(key, f32_value(-300.0))]);
        assert_eq!(backend.device().inputs()[0].fx_send_db, -300.0);
    }

    #[test]
    fn an_fx_send_record_on_the_uc_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x000b, 0);
        let changed = backend.apply(&[(key, f32_value(-6.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_typed_live_state_round_trips_the_fx_send() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x000b, 0);
        backend.apply(&[(key, f32_value(-6.0))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(restored.device().inputs()[0].fx_send_db, -6.0);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn an_ms_coding_record_reaches_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0008, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.contains(&(key, f32_value(1.0))));
        assert!(backend.device().inputs()[0].ms_proc);
        assert!(backend.device().inputs()[1].ms_proc);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::MsCoding))
            .expect("model M/S");
        assert_eq!(model.value, Value::Bool(true));
        assert_eq!(model.meta.sync, Sync::InSync);

        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(served.get(&key).copied(), Some(f32_value(1.0)));
    }

    #[test]
    fn an_ms_coding_record_on_a_split_pair_is_stored_per_channel() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        // The reference stores M/S coding per channel with no pair-state
        // gate (verified on the UC for both members of a split pair).
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split pair 0");
        backend.refresh_state();
        let key = channel_key(0, 0, 0x0008, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(!changed.is_empty());
        assert!(backend.device().inputs()[0].ms_proc);
    }

    #[test]
    fn a_no_op_ms_coding_does_not_change_the_sequence() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0008, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        let sequence = backend.sequence;
        let second = backend.apply(&[(key, f32_value(1.0))]);
        assert!(second.is_empty(), "a no-op M/S emitted a delta");
        assert_eq!(backend.sequence, sequence, "a no-op M/S rebuilt the state");
    }

    #[test]
    fn a_device_originated_ms_coding_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0].ms_proc = true;
        backend.device_mut().inputs_mut()[1].ms_proc = true;
        let key = channel_key(0, 0, 0x0008, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(1.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::MsCoding))
            .expect("model M/S");
        assert_eq!(model.value, Value::Bool(true));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_typed_live_state_round_trips_the_ms_coding() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0008, 0);
        backend.apply(&[(key, f32_value(1.0))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert!(restored.device().inputs()[0].ms_proc);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_hazard_field_is_stored_even_at_its_default() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let document: serde_json::Value = serde_json::from_slice(&typed).expect("json");
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let key = format!("input:{}:{}", id.port.0, id.lane);
        let fields = document["mixer"]["channels"][key.as_str()]["fields"]
            .as_object()
            .expect("fields");
        // Gain is 0 dB (the profile default) but is a physical hazard, so it
        // is stored explicitly.
        assert!(fields.contains_key("preamp_gain"), "gain default was omitted");
        // Mute is false (the profile default) and is not a hazard, so the
        // sparse document omits it.
        assert!(!fields.contains_key("mute"), "non-hazard default was stored");
    }

    #[test]
    fn a_hazard_field_is_not_materialized_from_a_default() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let mut document: serde_json::Value = serde_json::from_slice(&typed).expect("json");
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let key = format!("input:{}:{}", id.port.0, id.lane);
        document["mixer"]["channels"][key.as_str()]["fields"]
            .as_object_mut()
            .expect("fields")
            .remove("preamp_gain");
        let data = serde_json::to_vec(&document).expect("json");
        let mut mixer = crate::live_state::parse(&data)
            .expect("parse")
            .mixer
            .expect("mixer");
        mixer_projection::materialize(backend.device(), profile, &mut mixer);
        assert!(
            mixer.channels[&id].fields.get(&FieldId::PreampGain).is_none(),
            "materialize invented a hazard default"
        );
    }

    #[test]
    fn an_input_5_8_reference_write_sets_the_whole_group() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();

        let outcome = backend.set_input_number(5, FieldId::ReferenceLevel, 2.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().settings().line_in_ref_58, 2);
        for idx in 4..8 {
            assert_eq!(backend.device().inputs()[idx].ref_level, 2);
            let profile = mixer_profile::for_device(backend.device());
            let id = mixer_projection::family_id(profile, Family::Input, idx)
                .expect("group input");
            let field = backend.state.channels[&id]
                .fields
                .get(&FieldId::ReferenceLevel)
                .expect("group model field");
            assert_eq!(field.value, Value::Number(2.0));
        }
    }

    #[test]
    fn an_output_reference_write_sets_the_group_and_phones_pair() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();

        let outcome = backend.set_output_number(3, FieldId::ReferenceLevel, 2.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().settings().line_out_ref, 2);
        for idx in 2..8 {
            assert_eq!(backend.device().outputs()[idx].ref_level, 2);
        }

        let outcome = backend.set_output_number(1, FieldId::ReferenceLevel, 3.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().settings().phones_ref, 3);
        for idx in 0..2 {
            assert_eq!(backend.device().outputs()[idx].ref_level, 3);
        }
    }

    #[test]
    fn a_uc_reference_write_is_per_channel_for_inputs_and_grouped_for_outputs() {
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.refresh_state();

        // UC input reference levels are per channel (codes 0..=4); only
        // the addressed channel changes.
        let outcome = backend.set_input_number(5, FieldId::ReferenceLevel, 3.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().inputs()[5].ref_level, 3);
        assert_eq!(backend.device().inputs()[4].ref_level, 0);
        assert_eq!(backend.device().inputs()[0].ref_level, 0);

        let outcome = backend.set_output_number(3, FieldId::ReferenceLevel, 2.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().settings().line_out_ref, 2);
        for idx in 2..8 {
            assert_eq!(backend.device().outputs()[idx].ref_level, 2);
        }

        let outcome = backend.set_output_number(1, FieldId::ReferenceLevel, 3.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(backend.device().settings().phones_ref, 3);
        for idx in 0..2 {
            assert_eq!(backend.device().outputs()[idx].ref_level, 3);
        }
    }

    #[test]
    fn a_typed_load_restores_the_reference_groups() {
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        assert_eq!(
            source.set_input_number(4, FieldId::ReferenceLevel, 2.0),
            WriteOutcome::Acked
        );
        assert_eq!(
            source.set_output_number(2, FieldId::ReferenceLevel, 2.0),
            WriteOutcome::Acked
        );
        assert_eq!(
            source.set_output_number(0, FieldId::ReferenceLevel, 3.0),
            WriteOutcome::Acked
        );
        let state = source.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&state).expect("load");
        assert_eq!(restored.device().settings().line_in_ref_58, 2);
        for idx in 4..8 {
            assert_eq!(restored.device().inputs()[idx].ref_level, 2);
        }
        assert_eq!(restored.device().settings().line_out_ref, 2);
        for idx in 2..8 {
            assert_eq!(restored.device().outputs()[idx].ref_level, 2);
        }
        assert_eq!(restored.device().settings().phones_ref, 3);
        for idx in 0..2 {
            assert_eq!(restored.device().outputs()[idx].ref_level, 3);
        }
    }

    #[test]
    fn a_uc_typed_load_restores_the_reference_settings() {
        use totalcontrol_core::RmeDevice as _;
        let mut source = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        source.device_mut().set_line_in_ref(1).expect("line in ref");
        source.device_mut().set_line_out_ref(3).expect("line out ref");
        source.device_mut().set_phones_ref(2).expect("phones ref");
        source.refresh_state();
        // The UC has one input group and no 5-8 group.
        assert!(!source
            .state
            .settings
            .fields
            .contains_key(&FieldId::LineInRef_58));
        assert!(source
            .state
            .settings
            .fields
            .contains_key(&FieldId::LineInRef));

        let state = source.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        restored.load_live_state(&state).expect("load");
        assert_eq!(restored.device().settings().line_in_ref, 1);
        assert_eq!(restored.device().settings().line_out_ref, 3);
        assert_eq!(restored.device().settings().phones_ref, 2);
        assert!(!restored
            .state
            .settings
            .fields
            .contains_key(&FieldId::LineInRef_58));
    }

    #[test]
    fn a_linked_input_pair_mirrors_eq_enable() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend
            .device_mut()
            .set_input_pair_linked(0, true)
            .expect("join pair");
        backend.refresh_state();
        let changed = backend.apply(&[(channel_key(0, 0, 0x0016, 0), f32_value(1.0))]);
        assert!(changed.contains(&(channel_key(0, 0, 0x0016, 0), f32_value(1.0))));
        assert!(backend.device().inputs()[0].eq.expect("eq 0").enabled);
        assert!(
            backend.device().inputs()[1].eq.expect("eq 1").enabled,
            "the linked partner EQ did not mirror"
        );
    }

    #[test]
    fn a_linked_input_pair_mirrors_eq_numbers() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        if backend.device().input_pair_linked(0) {
            backend.device_mut().set_input_pair_linked(0, false).unwrap();
        }
        backend.device_mut().set_input_pair_linked(0, true).unwrap();
        backend.refresh_state();

        let outcome = backend.set_input_number(0, FieldId::EqBand1Gain, 6.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(
            backend.device().inputs()[1]
                .eq
                .expect("partner EQ")
                .bands[0]
                .gain_db,
            6.0
        );
        let profile = mixer_profile::for_device(backend.device());
        let partner = mixer_projection::family_id(profile, Family::Input, 1)
            .expect("input 1");
        let field = backend.state.channels[&partner]
            .fields
            .get(&FieldId::EqBand1Gain)
            .expect("partner model field");
        assert_eq!(field.value, Value::Number(6.0));
    }

    #[test]
    fn a_linked_output_pair_mirrors_eq_numbers() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        if backend.device().output_linked(1) {
            backend.device_mut().set_output_linked(1, false).unwrap();
        }
        backend.device_mut().set_output_linked(1, true).unwrap();
        backend.refresh_state();

        let outcome =
            backend.set_output_dsp(2, 0x001b, FieldId::EqBand1Gain, 6.0);
        assert_eq!(outcome, WriteOutcome::Acked);
        assert_eq!(
            backend.device().outputs()[3]
                .eq
                .expect("partner EQ")
                .bands[0]
                .gain_db,
            6.0
        );
        let profile = mixer_profile::for_device(backend.device());
        let partner =
            mixer_projection::output_id(backend.device(), profile, 3).expect("output 3");
        let field = backend.state.channels[&partner]
            .fields
            .get(&FieldId::EqBand1Gain)
            .expect("partner model field");
        assert_eq!(field.value, Value::Number(6.0));
    }

    #[test]
    fn a_hazard_write_is_rejected_while_the_device_is_unknown() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let phantom_before = backend.device().inputs()[0].phantom;
        let gain_before = backend.device().inputs()[0].gain;
        backend.device_state_known = false;

        let phantom = channel_key(0, 0, 0x000d, 0);
        let gain = channel_key(0, 0, 0x0005, 0);
        let changed = backend.apply(&[
            (phantom, f32_value(if phantom_before { 0.0 } else { 1.0 })),
            (gain, f32_value(10.0)),
        ]);
        assert!(changed.is_empty());
        assert_eq!(backend.device().inputs()[0].phantom, phantom_before);
        assert_eq!(backend.device().inputs()[0].gain, gain_before);
    }

    #[test]
    fn a_loaded_gain_clamps_to_the_target_profile_bound() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let mut document: serde_json::Value = serde_json::from_slice(&typed).expect("json");
        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 2).expect("input 2");
        let key = format!("input:{}:{}", id.port.0, id.lane);
        document["mixer"]["channels"][key.as_str()]["fields"]["preamp_gain"]
            ["value"]["value"] = serde_json::json!(100.0);
        let data = serde_json::to_vec(&document).expect("json");

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&data).expect("load");
        // UCX inputs 3/4 top out at 24 steps (12 dB, 0.5 dB per step).
        assert_eq!(restored.device().inputs()[2].gain, Some(24));
    }

    #[test]
    fn the_input_eq_records_reach_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let cases: &[(u16, FieldId, f32)] = &[
            (0x0016, FieldId::EqEnabled, 1.0),
            (0x0015, FieldId::LowCutEnabled, 1.0),
            (0x0017, FieldId::LowCutSlope, 2.0),
            (0x0018, FieldId::LowCutFreq, 120.0),
            (0x0019, FieldId::EqBand1Freq, 100.0),
            (0x001a, FieldId::EqBand1Q, 2.0),
            (0x001b, FieldId::EqBand1Gain, 6.0),
            (0x001c, FieldId::EqBand2Freq, 800.0),
            (0x001d, FieldId::EqBand2Q, 1.5),
            (0x001e, FieldId::EqBand2Gain, -3.0),
            (0x001f, FieldId::EqBand3Freq, 6000.0),
            (0x0020, FieldId::EqBand3Q, 0.9),
            (0x0021, FieldId::EqBand3Gain, 4.0),
            (0x0022, FieldId::EqBand1Type, 0.0),
            (0x0023, FieldId::EqBand3Type, 2.0),
        ];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, field, value) in cases {
            let key = channel_key(0, 0, *property, 0);
            let changed = backend.apply(&[(key, f32_value(*value))]);
            assert!(
                changed.contains(&(key, f32_value(*value))),
                "{field:?} did not reach the served state"
            );
            let profile = mixer_profile::for_device(backend.device());
            let id = mixer_projection::family_id(profile, Family::Input, 0)
                .expect("input 0");
            let model = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(field))
                .expect("model EQ field");
            assert_eq!(model.meta.sync, Sync::InSync, "{field:?}");
        }
    }

    #[test]
    fn an_eq_record_on_a_channel_without_eq_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().inputs_mut()[4].eq = None;
        backend.refresh_state();
        let key = channel_key(0, 4, 0x0016, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn an_eq_record_on_the_uc_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 2, 0x0016, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_device_originated_eq_change_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0]
            .eq
            .as_mut()
            .expect("input 0 EQ")
            .enabled = true;
        let key = channel_key(0, 0, 0x0016, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(1.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::EqEnabled))
            .expect("model EQ enabled");
        assert_eq!(model.value, Value::Bool(true));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn the_eq_numeric_fields_clamp_to_the_device_range() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let cases: &[(u16, f32, f32)] = &[
            (0x0017, 9.0, 3.0),
            (0x0018, 1000.0, 500.0),
            (0x0019, 1.0, 20.0),
            (0x001a, 100.0, 5.0),
            (0x001b, 100.0, 20.0),
        ];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, requested, expected) in cases {
            let key = channel_key(0, 0, *property, 0);
            let changed = backend.apply(&[(key, f32_value(*requested))]);
            assert_eq!(changed, vec![(key, f32_value(*expected))], "{property:#06x}");
        }
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_eq() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, value) in [(0x0016, 1.0), (0x0018, 120.0), (0x001b, 6.0)] {
            let key = channel_key(0, 0, property, 0);
            backend.apply(&[(key, f32_value(value))]);
        }

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn the_input_dynamics_records_reach_the_device_and_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let cases: &[(u16, FieldId, f32)] = &[
            (0x0024, FieldId::AutoLevelEnabled, 1.0),
            (0x0025, FieldId::DynamicsEnabled, 1.0),
            (0x0026, FieldId::AutoMaxGain, 12.0),
            (0x0027, FieldId::AutoHeadroom, 9.0),
            (0x0028, FieldId::AutoRise, 3.0),
            (0x0029, FieldId::CompGain, 6.0),
            (0x002a, FieldId::CompAttack, 50.0),
            (0x002b, FieldId::CompRelease, 500.0),
            (0x002c, FieldId::CompThreshold, -20.0),
            (0x002d, FieldId::CompRatio, 4.0),
            (0x002e, FieldId::ExpThreshold, -40.0),
            (0x002f, FieldId::ExpRatio, 3.0),
        ];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, field, value) in cases {
            let key = channel_key(0, 0, *property, 0);
            let changed = backend.apply(&[(key, f32_value(*value))]);
            assert!(
                changed.contains(&(key, f32_value(*value))),
                "{field:?} did not reach the served state"
            );
            let profile = mixer_profile::for_device(backend.device());
            let id = mixer_projection::family_id(profile, Family::Input, 0)
                .expect("input 0");
            let model = backend
                .state
                .channels
                .get(&id)
                .and_then(|channel| channel.fields.get(field))
                .expect("model dynamics field");
            assert_eq!(model.meta.sync, Sync::InSync, "{field:?}");
        }
    }

    #[test]
    fn the_dynamics_numeric_fields_clamp_to_the_device_range() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let cases: &[(u16, f32, f32)] = &[
            (0x0026, 100.0, 18.0),
            (0x0027, 1.0, 3.0),
            (0x0028, 100.0, 9.9),
            (0x0029, 100.0, 30.0),
            (0x002a, 1000.0, 200.0),
            (0x002b, 1.0, 100.0),
            (0x002c, -100.0, -60.0),
            (0x002d, 100.0, 10.0),
            (0x002e, -200.0, -99.0),
            (0x002f, 100.0, 10.0),
        ];
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, requested, expected) in cases {
            let key = channel_key(0, 0, *property, 0);
            let changed = backend.apply(&[(key, f32_value(*requested))]);
            assert_eq!(changed, vec![(key, f32_value(*expected))], "{property:#06x}");
        }
    }

    #[test]
    fn a_dynamics_record_on_a_channel_without_dynamics_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().inputs_mut()[4].dynamics = None;
        backend.refresh_state();
        let key = channel_key(0, 4, 0x0025, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_dynamics_record_on_the_uc_is_rejected() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.refresh_state();
        let key = channel_key(0, 2, 0x0025, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn a_device_originated_dynamics_change_updates_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        backend.device_mut().inputs_mut()[0]
            .dynamics
            .as_mut()
            .expect("input 0 dynamics")
            .on = true;
        let key = channel_key(0, 0, 0x0025, 0);
        let changed = backend.poll_changes();
        assert!(changed.contains(&(key, f32_value(1.0))));

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 0).expect("input 0");
        let model = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::DynamicsEnabled))
            .expect("model dynamics enabled");
        assert_eq!(model.value, Value::Bool(true));
        assert_eq!(model.meta.sync, Sync::InSync);
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_dynamics() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.refresh_state();
        for (property, value) in [(0x0025, 1.0), (0x0029, 6.0), (0x002c, -20.0)] {
            let key = channel_key(0, 0, property, 0);
            backend.apply(&[(key, f32_value(value))]);
        }

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn an_input_boolean_above_channel_fifteen_reaches_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 16, 0x0002, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        assert!(backend.device().inputs()[16].mute);

        let profile = mixer_profile::for_device(backend.device());
        let id = mixer_projection::family_id(profile, Family::Input, 16).expect("input 16");
        let field = backend
            .state
            .channels
            .get(&id)
            .and_then(|channel| channel.fields.get(&FieldId::Mute))
            .expect("model mute");
        assert_eq!(field.value, Value::Bool(true));
        assert_eq!(field.meta.sync, Sync::InSync);
    }

    fn served_records(blob: &[u8]) -> std::collections::BTreeMap<[u8; 4], [u8; 4]> {
        decode_records(blob)
            .into_iter()
            .filter(|(key, _)| *key != SEQUENCE_KEY && *key != SESSION_ID_KEY)
            .collect()
    }

    #[test]
    fn a_typed_live_state_round_trips_the_served_state() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0002, 0);
        backend.apply(&[(key, f32_value(1.0))]);

        let typed = backend.persist_live_state();
        assert_eq!(typed.first(), Some(&b'{'));
        let document: serde_json::Value =
            serde_json::from_slice(&typed).expect("typed live state");
        assert_eq!(document["schema_version"], 3);
        assert_eq!(document["defaults_version"], 2);
        assert!(document["mixer"]["channels"].is_object());
        assert!(document["host"].is_object());
        assert!(!document["host"]["cells"]
            .as_array()
            .expect("host cells")
            .is_empty());
        assert!(document.get("host_records").is_none());

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert!(restored.device().inputs()[0].mute);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_typed_live_state_round_trips_the_input_phase() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0007, 0);
        backend.apply(&[(key, f32_value(1.0))]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        assert!(restored.device().inputs()[0].phase);
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_live_state_snapshot_encodes_the_same_document() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0002, 0);
        backend.apply(&[(key, f32_value(1.0))]);

        let snapshot = backend.live_state_snapshot();
        let encoded = crate::live_state::encode_snapshot(snapshot);
        assert_eq!(encoded, backend.persist_live_state());
    }

    #[test]
    fn a_change_advances_the_live_state_generation() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let before = backend.live_state_generation();
        let key = channel_key(0, 0, 0x0002, 0);
        backend.apply(&[(key, f32_value(1.0))]);
        assert_ne!(backend.live_state_generation(), before);
    }

    #[test]
    fn a_device_change_advances_the_live_state_generation() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.live_state_generation();
        backend.device_mut().inputs_mut()[0].mute = true;
        let _ = backend.poll_changes();
        assert_ne!(backend.live_state_generation(), before);
    }

    #[test]
    fn a_live_state_document_is_tied_to_its_device_model() {
        let ucx = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = ucx.persist_live_state();
        let mut uc = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let error = uc
            .load_live_state(&typed)
            .expect_err("a UCX document loaded on a UC");
        assert!(error.contains("Fireface UCX"), "{error}");
        assert!(error.contains("Fireface UC"), "{error}");
    }

    #[test]
    fn a_mock_opens_the_requested_model() {
        let uc = Device::open_model("mock", Some("uc")).expect("uc mock");
        assert!(matches!(&uc, Device::Mock(device) if device.is_uc()));
        assert_eq!(uc.default_name(), "Fireface UC (1)");
        let ucx = Device::open_model("mock", Some("ucx")).expect("ucx mock");
        assert!(matches!(&ucx, Device::Mock(device) if device.is_ucx()));
        assert_eq!(ucx.default_name(), "Fireface UCX (1)");
    }

    #[test]
    fn an_idle_poll_keeps_the_live_state_generation() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes();
        let before = backend.live_state_generation();
        let _ = backend.poll_changes();
        assert_eq!(backend.live_state_generation(), before);
    }

    #[test]
    fn the_sparse_document_omits_default_channel_fields() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let value: serde_json::Value = serde_json::from_slice(&typed).expect("json");
        let channels = value["mixer"]["channels"]
            .as_object()
            .expect("channels");
        assert!(channels
            .values()
            .all(|channel| channel["fields"].get("mute").is_none()));

        let key = channel_key(0, 0, 0x0002, 0);
        // The pair mirror is a separate law; use a split pair so this test
        // measures only the sparse default storage.
        backend.apply(&[(channel_key(0, 0, 0x0000, 0), f32_value(0.0))]);
        backend.apply(&[(key, f32_value(1.0))]);
        let typed = backend.persist_live_state();
        let value: serde_json::Value = serde_json::from_slice(&typed).expect("json");
        let channels = value["mixer"]["channels"]
            .as_object()
            .expect("channels");
        let stored: Vec<_> = channels
            .values()
            .filter(|channel| channel["fields"].get("mute").is_some())
            .collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0]["fields"]["mute"]["value"]["value"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn the_sparse_document_materializes_every_cell() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let parsed = crate::live_state::parse(&typed).expect("parse");
        let mut mixer = parsed.mixer.expect("mixer");
        let profile = mixer_profile::for_device(backend.device());
        let sparse = mixer.cells.len();
        mixer_projection::materialize(backend.device(), profile, &mut mixer);
        let projected = mixer_projection::project(backend.device(), profile);
        assert!(sparse < projected.cells.len(), "the document stored every cell");
        assert_eq!(mixer.cells.len(), projected.cells.len());
        for (key, cell) in &projected.cells {
            let materialized = mixer.cells.get(key).expect("materialized cell");
            assert_eq!(materialized.level.value, cell.level.value, "{key:?}");
            assert_eq!(materialized.pan.value, cell.pan.value, "{key:?}");
            assert_eq!(materialized.flags.value, cell.flags.value, "{key:?}");
        }
    }

    #[test]
    fn a_legacy_record_blob_loads_and_is_rewritten_as_typed() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let legacy = backend.persist();
        assert_ne!(legacy.first(), Some(&b'{'));

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&legacy).expect("legacy load");
        let typed = restored.persist_live_state();
        assert_eq!(typed.first(), Some(&b'{'));
        assert_eq!(
            served_records(&backend.blob()),
            served_records(&restored.blob())
        );
    }

    #[test]
    fn a_newer_typed_schema_version_is_rejected_without_changing_the_state() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let typed = backend.persist_live_state();
        let mut document: serde_json::Value =
            serde_json::from_slice(&typed).expect("typed live state");
        document["schema_version"] = serde_json::json!(4);
        let newer = serde_json::to_vec(&document).expect("newer document");

        let before = backend.blob();
        assert!(backend.load_live_state(&newer).is_err());
        assert_eq!(backend.blob(), before);
    }

    #[test]
    fn an_input_gain_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0005, 0);
        let changed = backend.apply(&[(key, f32_value(21.0))]);
        assert_eq!(changed, vec![(key, f32_value(21.0))]);
        assert_eq!(backend.device().inputs()[0].gain, Some(21));
    }

    #[test]
    fn input_switch_records_reach_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let phantom = channel_key(0, 0, 0x000d, 0);
        let instrument = channel_key(0, 2, 0x000e, 0);
        let phantom_on = backend.device().inputs()[0].phantom;
        let instrument_on = backend.device().inputs()[2].instrument;
        let changed = backend.apply(&[
            (phantom, f32_value(if phantom_on { 0.0 } else { 1.0 })),
            (instrument, f32_value(if instrument_on { 0.0 } else { 1.0 })),
        ]);
        assert_eq!(backend.device().inputs()[0].phantom, !phantom_on);
        assert_eq!(backend.device().inputs()[2].instrument, !instrument_on);
        // The delta carries only records the served state holds.  A hidden
        // channel's switch stays model state until the pair is split.
        assert!(!changed.is_empty());
        for (key, _) in &changed {
            assert!([phantom, instrument].contains(key), "{key:02x?}");
        }
    }

    #[test]
    fn channel_width_and_reference_records_reach_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let width = channel_key(0, 0, 0x0009, 0);
        let changed = backend.apply(&[(width, f32_value(0.5))]);
        assert_eq!(changed, vec![(width, f32_value(0.5))]);
        assert!((backend.device().inputs()[0].width - 0.5).abs() < 1e-6);
    }

    #[test]
    fn an_output_talkback_select_record_reaches_the_model() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(2, 0, 0x0011, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        let channel = display_to_internal(backend.device(), 0);
        assert_eq!(backend.device().outputs()[channel].talkback_select, 1);
    }

    #[test]
    fn control_room_state_reaches_the_blob() {
        use crate::record::{decode_records, f32_value};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        {
            let settings = backend.device_mut().settings_mut();
            settings.mono = true;
            settings.dim = true;
            settings.speaker_b_linked = true;
            settings.recall_db = -12.0;
            settings.external_input_channel = Some(6);
            settings.external_input_gain_db = -3.0;
        }
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(records[&[0x22, 0, 0, 0xb0]], f32_value(1.0));
        assert_eq!(records[&[0x1a, 0, 0, 0x30]], f32_value(1.0));
        assert_eq!(records[&[0x10, 0, 0, 0x30]], f32_value(1.0));
        assert_eq!(records[&[0x1f, 0, 0, 0x30]], f32_value(-12.0));
        assert_eq!(records[&[0x25, 0, 0, 0x30]], f32_value(6.0));
        assert_eq!(records[&[0x26, 0, 0, 0x30]], f32_value(-3.0));
    }

    #[test]
    fn control_room_fields_reach_the_blob_through_the_apply_path() {
        use crate::record::{decode_records, f32_value};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(0);
        let changed = backend.apply(&[
            ([0x10, 0, 0, 0x30], f32_value(1.0)),
            ([0x13, 0, 0, 0x30], f32_value(7.0)),
            ([0x19, 0, 0, 0x30], f32_value(1.0)),
            ([0x1f, 0, 0, 0x30], f32_value(-15.0)),
            ([0x25, 0, 0, 0x30], f32_value(6.0)),
            ([0x26, 0, 0, 0x30], f32_value(-3.0)),
            ([0x28, 0, 0, 0xb0], f32_value(3.0)),
        ]);
        assert!(changed.len() >= 7, "every field reaches the delta");
        for key in [
            [0x10, 0, 0, 0x30],
            [0x13, 0, 0, 0x30],
            [0x19, 0, 0, 0x30],
            [0x1f, 0, 0, 0x30],
            [0x25, 0, 0, 0x30],
            [0x26, 0, 0, 0x30],
            [0x28, 0, 0, 0xb0],
        ] {
            assert!(changed.iter().any(|(changed_key, _)| *changed_key == key));
        }
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(records[&[0x10, 0, 0, 0x30]], f32_value(1.0));
        // An odd channel numbers the pair; the served assignment is its base.
        assert_eq!(records[&[0x13, 0, 0, 0x30]], f32_value(6.0));
        assert_eq!(records[&[0x1f, 0, 0, 0x30]], f32_value(-15.0));
        assert_eq!(records[&[0x25, 0, 0, 0x30]], f32_value(6.0));
        assert_eq!(records[&[0x26, 0, 0, 0x30]], f32_value(-3.0));
        assert_eq!(records[&[0x28, 0, 0, 0xb0]], f32_value(3.0));
        assert_eq!(records[&[0x19, 0, 0, 0x30]], f32_value(1.0));
    }

    #[test]
    fn pfl_modes_reach_the_blob() {
        use crate::record::{decode_records, f32_value};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let live = [0x23, 0, 0, 0x30];
        let exclusive = [0x41, 0, 0, 0xb0];
        let changed = backend.apply(&[(live, f32_value(1.0)), (exclusive, f32_value(1.0))]);
        assert_eq!(changed.len(), 2);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(records[&live], f32_value(1.0));
        assert_eq!(records[&exclusive], f32_value(1.0));
    }

    #[test]
    fn a_pfl_record_flags_the_submix_cells() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x0023), f32_value(1.0))]);
        let key = channel_key(0, 0, 0x000a, 0);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        // The PFL transition changes the solo bit of the submix cells.
        assert!(changed.iter().any(|(changed_key, value)| {
            (changed_key[3] & 0x7f) == 0x40 && crate::record::value_f32(value) != 0.0
        }));
        assert!(backend.device().inputs()[0].pfl);
        assert!(!backend.device().solo(ChannelId::Input(0)).unwrap());
    }

    #[test]
    fn an_input_link_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0000, 0);
        let changed = backend.apply(&[(key, f32_value(0.0))]);
        assert!(changed.iter().any(|(changed_key, _)| *changed_key == key));
        // Splitting the pair makes the odd channel displayed, so its strip
        // records appear in the delta as well.
        assert!(changed
            .iter()
            .any(|(changed_key, _)| *changed_key == channel_key(0, 1, 0x0002, 0)));
        assert!(!backend.device().input_pair_linked(0));
    }

    #[test]
    fn a_meter_pre_post_set_is_consumed_without_state() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = block3_key(0x001e);
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert!(
            !changed.iter().any(|(changed_key, _)| *changed_key == key),
            "no delta for a record the unit does not serve"
        );
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(!blob.contains_key(&key), "0x001e is not served");
        assert!(
            !backend.extra.iter().any(|(extra_key, _)| *extra_key == key),
            "the set is not stored opaquely"
        );
    }

    #[test]
    fn a_reverb_block3_write_reaches_the_device_and_is_served() {
        use crate::record::{f32_value, value_f32};
        use crate::serialize::block3_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = block3_key(0x002e);
        let changed = backend.apply(&[(key, f32_value(300.0))]);
        assert!(changed.iter().any(|(changed_key, _)| *changed_key == key));
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&blob[&key]), 300.0);
        assert_eq!(backend.device().settings().reverb.unwrap().pre_delay_ms, 300);
    }

    #[test]
    fn a_reverb_block3_write_updates_the_typed_monitor_field() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(block3_key(0x002e), f32_value(300.0))]);
        let field = backend
            .state
            .monitor
            .global
            .fields
            .get(&FieldId::ReverbPreDelay)
            .expect("typed reverb pre-delay");
        assert_eq!(field.value, Value::Number(300.0));
    }

    #[test]
    fn a_typed_live_state_round_trips_the_effect_block() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[
            (block3_key(0x002e), f32_value(300.0)),
            (block3_key(0x0039), f32_value(0.7)),
            (block3_key(0x003c), f32_value(0.25)),
            (block3_key(0x0040), f32_value(0.4)),
        ]);

        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let reverb = restored.device().settings().reverb.expect("reverb block");
        assert_eq!(reverb.pre_delay_ms, 300);
        assert!((reverb.width - 70.0).abs() < 0.01);
        let echo = restored.device().settings().echo.expect("echo block");
        assert_eq!(echo.delay_ms, 250);
        assert!((echo.width - 40.0).abs() < 0.01);
    }

    #[test]
    fn the_uc_refuses_the_effect_block() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.apply(&[(block3_key(0x002e), f32_value(300.0))]);
        assert!(backend.device().settings().reverb.is_none());
        assert!(!backend
            .state
            .monitor
            .global
            .fields
            .contains_key(&FieldId::ReverbPreDelay));
        let projected = mixer_projection::project(
            backend.device(),
            mixer_profile::for_device(backend.device()),
        );
        assert!(!projected.monitor.global.fields.contains_key(&FieldId::ReverbPreDelay));
        assert!(!projected.monitor.global.fields.contains_key(&FieldId::EchoDelay));
    }

    #[test]
    fn a_preset_store_and_recall_round_trips_the_eq() {
        use crate::record::f32_value;
        use crate::serialize::block5_key;
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let gain = channel_key(0, 0, 0x001b, 0);
        backend.apply(&[(gain, f32_value(-12.0))]);
        // EQ, channel 0, family 0, slot 0.
        let store = block5_key(0x000b);
        let changed = backend.apply(&[(store, f32_value(0.0))]);
        assert!(changed.is_empty(), "store must not change the mixer");
        backend.apply(&[(gain, f32_value(6.0))]);
        let recall = block5_key(0x000a);
        backend.apply(&[(recall, f32_value(0.0))]);
        let eq = backend.device().inputs()[0].eq.expect("input 0 EQ");
        assert!((eq.bands[0].gain_db + 12.0).abs() < 0.01);
    }

    #[test]
    fn a_reverb_preset_store_and_recall_round_trips_the_pool() {
        use crate::record::f32_value;
        use crate::serialize::{block3_key, block5_key};
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pre_delay = block3_key(0x002e);
        backend.apply(&[(pre_delay, f32_value(123.0))]);
        // Reverb is family 2; group/channel are ignored.
        backend.apply(&[(block5_key(0x000b), f32_value(200.0))]);
        backend.apply(&[(pre_delay, f32_value(50.0))]);
        backend.apply(&[(block5_key(0x000a), f32_value(200.0))]);
        assert_eq!(backend.block3_value(0x002e), 123.0);
        assert_eq!(backend.device().settings().reverb.unwrap().pre_delay_ms, 123);
    }

    #[test]
    fn the_preset_pool_survives_a_state_round_trip() {
        use crate::record::{decode_records, f32_value};
        use crate::serialize::{block3_key, block5_key};
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let pre_delay = block3_key(0x002e);
        backend.apply(&[(pre_delay, f32_value(123.0))]);
        backend.apply(&[(block5_key(0x000b), f32_value(200.0))]);
        let saved = decode_records(&backend.persist());
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_state(&saved);
        restored.apply(&[(pre_delay, f32_value(50.0))]);
        restored.apply(&[(block5_key(0x000a), f32_value(200.0))]);
        assert_eq!(restored.block3_value(0x002e), 123.0);
    }

    #[test]
    fn a_factory_preset_applies_the_static_table() {
        use crate::record::f32_value;
        use crate::serialize::block5_key;
        use totalcontrol_core::presets::PRESET_FAMILIES;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let eq = PRESET_FAMILIES
            .iter()
            .find(|family| family.family == 0)
            .expect("EQ family");
        let position = eq
            .properties
            .iter()
            .position(|property| *property == 0x001b)
            .expect("band 1 gain");
        let expected = eq.factory[position][9]; // factory index 10, zero-based slot 9
        // EQ factory index 10 on input 0: group 0, channel 0, family 0, index 10.
        backend.apply(&[(block5_key(0x000c), f32_value(10.0))]);
        let input = &backend.device().inputs()[0];
        let gain = input.eq.expect("input 0 EQ").bands[0].gain_db;
        assert!((gain - expected).abs() < 0.01, "{gain} != {expected}");
    }

    #[test]
    fn the_output_fader_key_ignores_the_selected_submix() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The client puts the selected submix (14) in the property high byte.
        let key = [0, 14, 6, 0x42];
        let changed = backend.apply_client(&[(key, f32_value(-20.0))]);
        assert_eq!(changed.len(), 1);
        let channel = display_to_internal(backend.device(), 6);
        let volume = backend.device().outputs()[channel].volume;
        assert!((20.0 * volume.log10() + 20.0).abs() < 0.2, "{volume}");
    }

    #[test]
    fn a_linked_output_fader_preserves_the_balance() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        backend.device_mut().outputs_mut()[6].volume = 0.5;
        backend.device_mut().outputs_mut()[7].volume = 0.25;
        let key = [0, 0x0e, 6, 0x42];
        let changed = backend.apply_client(&[(key, f32_value(-6.0))]);
        // The state record is the fader key with the record-group bit, not
        // the client's control key.
        assert!(changed
            .iter()
            .any(|(changed_key, _)| changed_key[2] == 6 && (changed_key[3] & 0x7f) == 0x42));
        let left = backend.device().outputs()[6].volume;
        let right = backend.device().outputs()[7].volume;
        assert!((left / right - 2.0).abs() < 1e-3, "{left} {right}");
        assert!((20.0 * left.log10() + 6.0).abs() < 0.2, "{left}");

        // A fader run to silence and back must restore both sides.  The
        // right channel used to stay at zero and needed a balance touch.
        let _ = backend.apply_client(&[(key, f32_value(-200.0))]);
        assert!(backend.device().outputs()[6].volume < 1e-3);
        assert!(backend.device().outputs()[7].volume < 1e-3);
        let _ = backend.apply_client(&[(key, f32_value(0.0))]);
        let left = backend.device().outputs()[6].volume;
        let right = backend.device().outputs()[7].volume;
        assert!(left > 0.0 && right > 0.0, "{left} {right}");
        assert!((left / right - 2.0).abs() < 1e-2, "{left} {right}");
    }

    #[test]
    fn a_state_load_does_not_replay_recall() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let main = [0x11, 0x00, 0x00, 0xb0];
        let fader = [0x00, 0x00, 0x06, 0xc2];
        let recall = [0x1f, 0x00, 0x00, 0x30];
        let records = [
            (main, f32_value(6.0)),
            (fader, f32_value(-25.16)),
            (recall, f32_value(-12.0)),
        ];
        let _ = backend.load_state(&records);
        let level = 20.0 * backend.device().outputs()[6].volume.log10();
        assert!((level + 25.16).abs() < 0.2, "{level}");
        let blob: std::collections::BTreeMap<_, _> = crate::record::decode_records(&backend.blob())
                .into_iter()
                .collect();
        assert!((crate::record::value_f32(&blob[&recall]) + 12.0).abs() < 1e-6);

        // A recall the client sends after the load still moves the fader.
        let _ = backend.apply(&[(recall, f32_value(-10.0))]);
        let level = 20.0 * backend.device().outputs()[6].volume.log10();
        assert!((level + 10.0).abs() < 0.2, "{level}");
        let blob: std::collections::BTreeMap<_, _> = crate::record::decode_records(&backend.blob())
                .into_iter()
                .collect();
        assert!((crate::record::value_f32(&blob[&recall]) + 10.0).abs() < 1e-6);
    }

    #[test]
    fn a_state_load_keeps_autoset() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 0, 0x0010, 0);
        let _ = backend.load_state(&[(key, f32_value(1.0))]);
        assert!(backend.device().inputs()[0].autoset);
        let blob: std::collections::BTreeMap<_, _> = crate::record::decode_records(&backend.blob())
                .into_iter()
                .collect();
        assert_eq!(blob[&key], f32_value(1.0));
    }

    #[test]
    fn a_state_load_preserves_unmapped_records() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let unknown = [0x30, 0x00, 0x00, 0xb0];
        let status = [0x06, 0x00, 0x00, 0xa0];
        let fader = [0x00, 0x00, 0x06, 0xc2];
        let records = [
            (unknown, f32_value(18000.0)),
            (status, f32_value(1.0)),
            (fader, f32_value(-12.0)),
        ];
        let _ = backend.load_state(&records);
        let blob = crate::record::decode_records(&backend.blob());
        assert!(blob.iter().any(|(key, value)| *key == unknown
            && (crate::record::value_f32(value) - 18000.0).abs() < 1e-3));
        assert!(blob
            .iter()
            .any(|(key, value)| *key == status
                && (crate::record::value_f32(value) - 1.0).abs() < 1e-6));
        assert!(blob.iter().any(|(key, _)| *key == fader));
    }

    #[test]
    fn a_client_write_is_not_reported_as_a_device_change() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let _ = backend.poll_changes();
        let key = [0, 0, 6, 0xc2];
        let _ = backend.apply_client(&[(key, f32_value(-6.0))]);
        let changed = backend.poll_changes();
        assert!(changed.is_empty(), "{changed:?}");
    }

    #[test]
    fn a_device_change_after_a_client_write_is_reported() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let _ = backend.poll_changes();
        let client_key = [0, 0, 6, 0xc2];
        let _ = backend.apply_client(&[(client_key, f32_value(-6.0))]);
        backend.device_mut().outputs_mut()[0].volume = 0.1;
        let changed = backend.poll_changes();
        assert!(changed
            .iter()
            .any(|(key, _)| key[2] == 0 && (key[3] & 0x7f) == 0x42));
        assert!(!changed.iter().any(|(key, _)| *key == client_key));
    }

    #[test]
    fn poll_changes_reports_a_device_side_change() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.poll_changes(); // seed the last state
        backend.device_mut().outputs_mut()[0].volume = 0.1;
        let changed = backend.poll_changes();
        assert!(!changed.is_empty());
    }

    #[test]
    fn a_control_room_switch_reaches_the_device() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = [0x22, 0, 0, 0xb0]; // Monitor Mono
        let changed = backend.apply_client(&[(key, f32_value(1.0))]);
        assert_eq!(changed.len(), 1);
        assert!(backend.device().settings().mono);
    }

    #[test]
    fn a_fader_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = fader_key(0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let channel = display_to_internal(backend.device(), 0);
        let volume = backend.device().outputs()[channel].volume;
        assert!((volume - 0.501).abs() < 0.01, "{volume}");
    }

    #[test]
    fn the_default_block5_names_are_served() {
        use crate::serialize::block5_key;
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(
            blob.keys()
                .filter(|key| crate::serialize::block5_chunk(backend.device(), key).is_some())
                .count(),
            992,
            "118 named slots and 6 layout slots, eight chunks each"
        );
        assert_eq!(blob[&block5_key(0x0014)], *b"Mix ");
        assert_eq!(blob[&block5_key(0x0114)], *b"1\0\0\0");
        assert_eq!(blob[&block5_key(0x2014)], *b"Layo");
        assert_eq!(blob[&block5_key(0x2114)], *b"ut 1");
        // The captured UCX table has sixteen reverb, echo and Room EQ slots
        // and thirty <Empty> slots.  The last slot of each base is served.
        assert_eq!(blob[&block5_key(0x00af)], *b"Reve");
        assert_eq!(blob[&block5_key(0x00bf)], *b"Echo");
        assert_eq!(blob[&block5_key(0x00dd)], *b"<Emp");
        assert_eq!(blob[&block5_key(0x00ef)], *b"Room");
        assert_eq!(blob[&block5_key(0x009f)], *b"Dyna");
        assert_eq!(blob[&block5_key(0x049f)], *b"16\0\0");
        for slot in 0..30u16 {
            assert_eq!(
                blob[&block5_key(0x00c0 + slot)],
                *b"<Emp",
                "empty slot {slot}"
            );
        }
    }

    #[test]
    fn block3_factory_defaults_are_served_and_can_be_changed() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        use totalcontrol_core::channel::Reverb;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // The typed effect fields carry the device's current values; the
        // table is the fallback for properties the model does not hold.
        assert_eq!(
            blob[&block3_key(0x0030)],
            f32_value(Reverb::default().high_cut_hz as f32)
        );
        assert_eq!(
            blob[&block3_key(0x002d)],
            f32_value(Reverb::default().kind as f32)
        );
        assert_eq!(blob[&block3_key(0x001b)], f32_value(-20.0));
        assert_eq!(blob[&block3_key(0x001f)], f32_value(-10.0));
        // The wire table excludes the three internal recall values.
        for property in [0x001c, 0x001d, 0x0021] {
            assert!(!blob.contains_key(&block3_key(property)), "{property:#06x}");
        }

        let key = block3_key(0x002d);
        let _ = backend.apply(&[(key, f32_value(14.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&key], f32_value(14.0));
    }

    #[test]
    fn block3_defaults_match_the_descriptor_template() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;
        // The third float of each entry in the server descriptor template at
        // 0x1401e8f60.  The template stores minimum, maximum, default, step.
        const EXPECTED: &[(u16, f32)] = &[
            (0x0000, 0.0),
            (0x0001, 1.0),
            (0x0002, 1.0),
            (0x0003, 0.0),
            (0x0004, 0.0),
            (0x0005, 0.0),
            (0x0006, 0.0),
            (0x0007, 0.0),
            (0x0008, 0.0),
            (0x0009, 0.0),
            (0x000a, 0.0),
            (0x000b, 0.0),
            (0x000c, 0.0),
            (0x000d, 0.0),
            (0x000e, 0.0),
            (0x000f, 1.0),
            (0x0010, 1.0),
            (0x0011, 6.0),
            (0x0012, -1.0),
            (0x0013, -1.0),
            (0x0014, -1.0),
            (0x0015, -1.0),
            (0x0016, -1.0),
            (0x0017, 0.0),
            (0x0018, -1.0),
            (0x0019, 0.0),
            (0x001a, 0.0),
            (0x001b, -20.0),
            // 0x001e is transmitted only with the meter pre/post capability.
            // The UCX does not report it.
            (0x001f, -10.0),
            (0x0020, 0.0),
            (0x0022, 0.0),
            (0x0023, 0.0),
            (0x0024, 0.0),
            (0x0025, -1.0),
            (0x0026, -3.0),
            (0x0027, 0.0),
            (0x0028, -1.0),
            (0x0029, -1.0),
            (0x002a, -20.0),
            (0x002b, -20.0),
            (0x002c, 0.0),
            (0x002d, 2.0),
            (0x002e, 20.0),
            (0x002f, 20.0),
            (0x0030, 18000.0),
            (0x0031, 100.0),
            (0x0032, 80.0),
            (0x0033, 200.0),
            (0x0034, 1.0),
            (0x0035, 3.0),
            (0x0036, 18000.0),
            (0x0037, 100.0),
            (0x0038, -3.0),
            (0x0039, 0.6),
            (0x003a, 0.0),
            (0x003b, 0.0),
            (0x003c, 0.6),
            (0x003d, 20.0),
            (0x003e, 0.0),
            (0x003f, -3.0),
            (0x0040, 0.6),
            (0x0041, 0.0),
        ];
        let device = MockDevice::open_ucx().expect("mock opens");
        let blob: std::collections::BTreeMap<_, _> =
            crate::serialize::default_block3(&device).into_iter().collect();
        assert_eq!(EXPECTED.len(), 62);
        for (property, value) in EXPECTED {
            assert_eq!(
                blob.get(&block3_key(*property)),
                Some(&f32_value(*value)),
                "property {property:#06x}"
            );
        }
    }

    #[test]
    fn a_client_block5_scalar_is_stored_and_restored() {
        use crate::record::f32_value;
        use crate::serialize::block5_key;
        let key = block5_key(0x001f);
        let value = f32_value(3.5);
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let changed = backend.apply(&[(key, value)]);
        assert_eq!(changed, vec![(key, value)]);
        let blob = backend.blob();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = restored.load_state(&decode_records(&blob));
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&restored.blob()).into_iter().collect();
        assert_eq!(records[&key], value);
    }

    #[test]
    fn a_client_block5_name_is_stored_and_restored() {
        use crate::serialize::block5_key;
        let key = block5_key(0x0014);
        let value = *b"ZEQ\0";
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // The client writes all eight chunks of the slot; chunk 7 commits.
        let mut records = Vec::new();
        for chunk in 0..8u16 {
            let value = if chunk == 0 { value } else { [0u8; 4] };
            records.push((block5_key(0x0014 + 0x100 * chunk), value));
        }
        let _ = backend.apply(&records);
        let blob = backend.blob();
        let before: std::collections::BTreeMap<_, _> =
            decode_records(&blob).into_iter().collect();
        assert_eq!(before[&key], value);

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let records = decode_records(&blob);
        let _ = restored.load_state(&records);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&restored.blob()).into_iter().collect();
        assert_eq!(records[&key], value);
    }

    #[test]
    fn a_block5_chunk_before_chunk_seven_does_not_commit() {
        use crate::record::value_text;
        use crate::serialize::block5_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.apply(&[(block5_key(0x0014), *b"ZZZ\0")]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_text(&records[&block5_key(0x0014)]), "Mix ");
    }

    #[test]
    fn block5_name_buffer_is_global_across_slots() {
        use crate::record::value_text;
        use crate::serialize::block5_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Slot A chunk 0 and 1, no commit.
        let _ = backend.apply(&[
            (block5_key(0x0014), *b"AAAA"),
            (block5_key(0x0114), *b"BBBB"),
        ]);
        // Slot B chunks 2..7 commit the global buffer: chunks 0 and 1
        // still hold slot A's bytes.
        let mut records = Vec::new();
        for chunk in 2..8u16 {
            records.push((block5_key(0x0015 + 0x100 * chunk), [0u8; 4]));
        }
        let _ = backend.apply(&records);
        // Slot A chunk 0 zeroes the buffer; chunks 1..7 commit the rest.
        let mut records = vec![(block5_key(0x0014), *b"CCCC")];
        for chunk in 1..8u16 {
            records.push((block5_key(0x0014 + 0x100 * chunk), [0u8; 4]));
        }
        let _ = backend.apply(&records);
        let served: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_text(&served[&block5_key(0x0015)]), "AAAA");
        assert_eq!(value_text(&served[&block5_key(0x0115)]), "BBBB");
        assert_eq!(value_text(&served[&block5_key(0x0014)]), "CCCC");
        assert_eq!(served[&block5_key(0x0114)], [0u8; 4]);
    }

    #[test]
    fn reset_channel_names_clears_user_labels() {
        use crate::record::{f32_value, value_text};
        use crate::serialize::block5_key;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let chunks: [[u8; 4]; 4] = [*b"Voca", *b"l\0\0\0", [0; 4], [0; 4]];
        for (chunk, value) in chunks.iter().enumerate() {
            let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
            let _ = backend.apply(&[(key, *value)]);
        }
        let _ = backend.apply(&[(block5_key(0x0006), f32_value(0.0))]);
        let served = served_records(&backend.blob());
        let name: String = (0..4)
            .map(|chunk| {
                let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
                value_text(&served[&key])
            })
            .collect();
        assert_eq!(name, "");
        // The cleared label stays cleared through a persist round trip.
        let typed = backend.persist_live_state();
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let served = served_records(&restored.blob());
        let name: String = (0..4)
            .map(|chunk| {
                let key = channel_key(0, 0, 0x0001 + ((chunk as u16) << 8), 0);
                value_text(&served[&key])
            })
            .collect();
        assert_eq!(name, "");
    }

    #[test]
    fn a_snapshot_store_and_recall_round_trip() {
        use crate::record::{f32_value, value_f32};
        use crate::serialize::{block3_key, block5_key};
        use crate::state_map::channel_key;
        let mute = channel_key(0, 0, 0x0002, 0);
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.apply(&[(mute, f32_value(1.0))]);
        // Store is consumed: never stored or echoed as state.
        let changed = backend.apply(&[(block5_key(0x0007), f32_value(0.0))]);
        assert!(
            !changed
                .iter()
                .any(|(key, _)| *key == block5_key(0x0007)),
            "the store command is not state"
        );
        let _ = backend.apply(&[(mute, f32_value(0.0))]);
        let typed = backend.persist_live_state();

        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        restored.load_live_state(&typed).expect("typed load");
        let _ = restored.apply(&[(block5_key(0x0008), f32_value(0.0))]);
        let served = served_records(&restored.blob());
        assert_eq!(value_f32(&served[&mute]), 1.0, "recall restores the mute");
        assert_eq!(
            value_f32(&served[&block3_key(0x0000)]),
            1.0,
            "block-3 0x0000 carries the one-based slot"
        );
    }

    #[test]
    fn a_snapshot_store_marks_current_and_recall_keeps_names() {
        use crate::record::{f32_value, value_f32};
        use crate::serialize::{block3_key, block5_key};
        use crate::state_map::channel_key;
        let name0 = channel_key(0, 0, 0x0001, 0);
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.apply(&[(name0, f32_value(f32::from_le_bytes(*b"TEST")))]);
        let _ = backend.apply(&[(block5_key(0x0007), f32_value(1.0))]);
        let served = served_records(&backend.blob());
        assert_eq!(
            value_f32(&served[&block3_key(0x0000)]),
            2.0,
            "store marks the one-based slot current"
        );
        let _ = backend.apply(&[(name0, f32_value(0.0))]);
        let _ = backend.apply(&[(block5_key(0x0008), f32_value(1.0))]);
        let served = served_records(&backend.blob());
        assert_eq!(
            value_f32(&served[&name0]),
            0.0,
            "recall does not restore strip names"
        );
    }

    #[test]
    fn a_snapshot_recall_leaves_hide_state_alone() {
        use crate::record::{f32_value, value_f32};
        use crate::serialize::block5_key;
        use crate::state_map::channel_key;
        let hide = channel_key(0, 0, 0x0030, 0);
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let _ = backend.apply(&[(hide, f32_value(1.0))]);
        let _ = backend.apply(&[(block5_key(0x0007), f32_value(0.0))]);
        let _ = backend.apply(&[(hide, f32_value(-1.0))]);
        let _ = backend.apply(&[(block5_key(0x0008), f32_value(0.0))]);
        let served = served_records(&backend.blob());
        assert_eq!(
            value_f32(&served[&hide]),
            -1.0,
            "snapshot recall does not restore hide state"
        );
    }

    #[test]
    fn an_unknown_record_is_stored_and_echoed() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = [0x09, 0x09, 0x09, 0x0b];
        let changed = backend.apply(&[(key, f32_value(1.0))]);
        assert_eq!(changed, vec![(key, f32_value(1.0))]);
        let blob: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(blob[&key], f32_value(1.0));
    }

    #[test]
    fn an_unknown_device_is_rejected() {
        assert!(Device::open("nonexistent").is_err());
    }

    #[test]
    fn a_matrix_clear_zeros_cell_pan_and_flags() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let level = cell_key(4, 2, 0, 0);
        let pan = cell_key(4, 2, 1, 0);
        let flags = cell_key(4, 2, 2, 0);
        backend.apply(&[
            (level, f32_value(-6.0)),
            (pan, f32_value(-50.0)),
            (flags, f32_value(64.0)),
        ]);
        // A dirty global solo must not survive the settings pass.
        backend.apply(&[(
            crate::serialize::block3_key(0x0002),
            f32_value(1.0),
        )]);
        // PFL uses the channel-level solo scope; the reset must clear it.
        backend.apply(&[(
            crate::state_map::channel_key(0, 4, 0x000a, 0),
            f32_value(1.0),
        )]);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(records[&level], f32_value(-300.0));
        assert_eq!(records[&pan], f32_value(0.0));
        assert_eq!(records[&flags], f32_value(0.0));
    }

    #[test]
    fn a_loaded_cell_leaf_wins_over_the_split_projection() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Playback 6 -> hardware destination 2, stored at an arbitrary level
        // that the split-aware serializer would otherwise project to -300.
        let key = cell_key(6, 2, 0, 1);
        backend.load_state(&[(key, f32_value(-73.035))]);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(
            (value_f32(&records[&key]) + 73.035).abs() < 0.02,
            "loaded cell leaf survived: {}",
            value_f32(&records[&key])
        );
    }

    #[test]
    fn a_linked_output_hides_a_stale_odd_fader_record() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Field 2 of an output fader is carried opaquely.  The odd side of a
        // linked pair has no fader, so the stale record is not served.
        let hidden = fader_key(1, 2);
        backend.apply(&[(hidden, f32_value(0.0))]);
        backend.device_mut().set_output_linked(0, true).unwrap();
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(!records.contains_key(&hidden));
    }

    #[test]
    fn host_only_strip_fields_are_served_and_reset() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        use totalcontrol_core::RmeDevice as _;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let keys = [
            channel_key(0, 0, 0x0006, 0),
            channel_key(0, 0, 0x0032, 0),
            channel_key(1, 0, 0x0006, 0),
            channel_key(2, 0, 0x0006, 0),
        ];
        let fresh: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for key in keys {
            assert_eq!(value_f32(&fresh[&key]), 0.0, "{key:02x?} is served");
        }
        backend.apply(&[(keys[0], f32_value(1.0))]);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);
        let after: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&after[&keys[0]]), 0.0);
    }

    #[test]
    fn a_uc_reset_serves_no_eq_or_dynamics_records() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        // Dirty every EQ/dynamics property, then Total Reset.
        let mut dirty = Vec::new();
        for property in 0x0015..=0x002f {
            dirty.push((channel_key(0, 0, property, 0), f32_value(3.0)));
        }
        backend.apply(&dirty);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);
        // An EQ record remembered from a loaded document must not be
        // served either.
        backend.remember_extra(channel_key(0, 0, 0x0025, 0), f32_value(3.0));
        let records = decode_records(&backend.blob());
        for (key, _) in &records {
            let element = key[2] as u16 | (key[3] as u16) << 8;
            let block = (element >> 12) & 0x7;
            let property = key[0] as u16 | (key[1] as u16) << 8;
            assert!(
                block > 2
                    || crate::state_map::cell_source_block(key).is_some()
                    || !(0x0015..=0x002f).contains(&property),
                "UC serves EQ/dynamics record {key:02x?}"
            );
        }
    }

    #[test]
    fn the_mock_kind_honours_the_uc_model() {
        use totalcontrol_core::fireface::device::Model;
        let uc = Device::open_model("mock", Some("uc")).expect("open uc mock");
        assert_eq!(uc.model(), Model::Uc);
        assert_eq!(uc.default_name(), "Fireface UC (1)");
        let ucx = Device::open_model("mock", Some("ucx")).expect("open ucx mock");
        assert_eq!(ucx.model(), Model::Ucx);
        let by_identity =
            Device::open_identity("mock", Some("uc"), None).expect("open uc by identity");
        assert_eq!(by_identity.model(), Model::Uc);
    }

    #[test]
    fn total_reset_restores_every_served_block3_index() {
        use crate::record::f32_value;
        use crate::serialize::{block3_key, default_block3};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let defaults: std::collections::BTreeMap<_, _> =
            default_block3(backend.device()).into_iter().collect();
        let dirty: Vec<_> = defaults
            .keys()
            .filter_map(|key| {
                let property = key[0] as u16 | (key[1] as u16) << 8;
                ((1..=0x40).contains(&property) && property != 0x001e)
                    .then_some((*key, f32_value(42.0)))
            })
            .collect();
        backend.apply(&dirty);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for (key, value) in &defaults {
            let property = key[0] as u16 | (key[1] as u16) << 8;
            if !(1..=0x40).contains(&property) || property == 0x001e {
                continue;
            }
            assert_eq!(
                records.get(key),
                Some(value),
                "block 3 property {property:#06x} survived Total Reset"
            );
        }
        assert_eq!(records[&block3_key(0x0011)], f32_value(6.0));
    }

    #[test]
    fn total_reset_drops_a_hidden_playback_strip_record() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // Playback 5 is the hidden odd side of a linked pair after the
        // factory link pass.  The host serves only 0x05, 0x07 and 0x33 there.
        let hidden = channel_key(1, 5, 0x0003, 0);
        backend.apply(&[(hidden, f32_value(-21.3))]);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert!(
            !records.contains_key(&hidden),
            "the hidden playback strip record is not served"
        );
    }

    #[test]
    fn total_reset_clears_a_hidden_channel_fx_return() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 1, 0x0003, 0);
        backend.apply(&[(key, f32_value(-21.3))]);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), -65.0);
    }

    #[test]
    fn total_reset_clears_a_digital_input_gain() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::channel_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = channel_key(0, 16, 0x0005, 0);
        backend.apply(&[(key, f32_value(63.0))]);
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(5002.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(value_f32(&records[&key]), 0.0);
    }

    #[test]
    fn a_cell_at_the_off_threshold_is_removed() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let block = wire_block(backend.device(), 2);
        let cell = cell_key(0, 2, 0, 0);

        backend.apply(&[(cell, f32_value(-64.9))]);
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .is_some());

        backend.apply(&[(cell, f32_value(-65.0))]);
        assert!(backend
            .device()
            .matrix_cell(ChannelId::Input(0), block)
            .is_none());
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        // A direct cell write stores the sent leaf: the host does not
        // replace the value at read time.  The routing itself is removed at
        // the -65 dB threshold.
        assert_eq!(value_f32(&records[&cell]), -65.0);
    }

    #[test]
    fn a_routing_reset_falls_back_to_the_main_display_default() {
        use crate::record::f32_value;
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(1000.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        assert_eq!(records[&cell_key(0, 0, 0, 0)], f32_value(-65.0));
        assert_eq!(records[&cell_key(0, 0, 0, 1)], f32_value(-65.0));
    }

    #[test]
    fn the_monitor_pass_uses_the_factory_main_level() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.device_mut().settings_mut().main_out = Some(3);
        backend.device_mut().settings_mut().recall_db = -20.0;
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(4000.0))]);

        let main = backend.device().settings().main_out.expect("main out");
        let channel = display_channel(backend.device(), main);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let level = value_f32(&records[&fader_key(channel as u8, 0)]);
        assert!((level + 10.0).abs() < 0.01, "{level}");
    }

    #[test]
    fn a_split_output_pair_carries_the_balance_on_both_faders() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::{channel_key, fader_key};
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[(fader_key(0, 1), f32_value(0.4))]);
        backend.apply(&[(channel_key(2, 0, 0x0000, 0), f32_value(0.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let left = value_f32(&records[&fader_key(0, 1)]);
        let right = value_f32(&records[&fader_key(1, 1)]);
        assert!((left - 0.4).abs() < 0.01, "{left}");
        assert!((right - 0.4).abs() < 0.01, "{right}");
    }

    #[test]
    fn the_transport_diagnostics_wire_shape_carries_the_counters() {
        let diagnostics = totalcontrol_core::fireface::abi::HwdepDiagnostics {
            out_underruns: 2,
            in_overruns: 1,
            ring_max_stall_ns: 1234,
            run_seq: 7,
            ..Default::default()
        };
        let value = serde_json::to_value(diagnostics).expect("serialize");
        assert_eq!(value["out_underruns"], serde_json::json!(2));
        assert_eq!(value["in_overruns"], serde_json::json!(1));
        assert_eq!(value["ring_max_stall_ns"], serde_json::json!(1234));
        assert_eq!(value["run_seq"], serde_json::json!(7));
    }

    #[test]
    fn the_audio_snapshot_carries_and_writes_the_reference_levels() {
        let mut backend = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let before = backend.audio_snapshot().expect("device");
        assert_eq!(before["line_in_ref"], serde_json::json!(0));
        assert_eq!(before["line_out_ref"], serde_json::json!(2));
        assert_eq!(before["phones_ref"], serde_json::json!(1));

        let after = backend
            .apply_audio(&serde_json::json!({
                "line_in_ref": 3,
                "line_out_ref": 1,
                "phones_ref": 2,
            }))
            .expect("reference levels write");
        assert_eq!(after["line_in_ref"], serde_json::json!(3));
        assert_eq!(after["line_out_ref"], serde_json::json!(1));
        assert_eq!(after["phones_ref"], serde_json::json!(2));
    }

    #[test]
    fn the_ucx_line_in_reference_58_is_one_shared_group() {
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let before = backend.audio_snapshot().expect("device");
        assert_eq!(before["line_in_ref_58"], serde_json::json!(0));
        let after = backend
            .apply_audio(&serde_json::json!({"line_in_ref_58": 2}))
            .expect("line in 5-8 reference write");
        assert_eq!(after["line_in_ref_58"], serde_json::json!(2));
        assert_eq!(backend.device().settings().line_in_ref_58, 2);

        // On the UC the same shared group is the UC `line_in_ref` word.
        let mut uc = CoreBackend::new(MockDevice::open_uc().expect("mock opens"));
        let before = uc.audio_snapshot().expect("device");
        assert_eq!(before["line_in_ref_58"], serde_json::json!(0));
        let after = uc
            .apply_audio(&serde_json::json!({"line_in_ref_58": 3}))
            .expect("UC line in 5-8 reference write");
        assert_eq!(after["line_in_ref_58"], serde_json::json!(3));
        assert_eq!(uc.device().settings().line_in_ref, 3);
    }

    #[test]
    fn straight_playback_to_main_sets_the_main_display_to_unity() {
        use crate::record::{f32_value, value_f32};
        use crate::state_map::cell_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        backend.apply(&[([0x05, 0x00, 0x00, 0xd0], f32_value(3000.0))]);

        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        for playback in [0u8, 2, 4, 6, 8] {
            let level = value_f32(&records[&cell_key(playback, 0, 0, 1)]);
            assert!(level.abs() < 0.01, "playback {playback}: {level}");
        }
    }
}
