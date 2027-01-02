//! Typed live-state document and legacy migration.
//!
//! The document is the versioned persistence shape of the mixer model.  It
//! carries the typed mixer state and the typed host stores: the authoritative
//! cells, host-only channel fields, link leaves, block 5 slots, the private
//! preset pool, opaque records and the Control Room runtime values.
//!
//! A schema-1 document carried the whole record set in `host_records`.  It is
//! accepted as a migration input and rewritten as schema 2 on the next save.
//! A legacy record blob remains a migration input and a Remote export.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use totalcontrol_core::RmeDevice;

use crate::mixer_model::{
    CellFlags, CellState, ChannelId, ChannelState, Destination, Family, FieldId, FieldValue,
    MixerState, MonitorPath, PathId, Source, Value, ValueMeta, REGISTRY,
};
use crate::mixer_profile::DeviceProfile;
use crate::record::{decode_records, Key, Record};

/// The current typed live-state schema version.
pub const SCHEMA_VERSION: u32 = 3;
/// The capability version written into the profile section.
const CAPABILITY_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfileDocument {
    pub model: String,
    pub capability_version: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfigurationDocument {
    pub sample_rate: u32,
    pub clock_source: String,
    pub pitch_percent: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceObservation {
    pub observed_at_unix: u64,
    pub firmware: Option<u32>,
    pub configuration: ConfigurationDocument,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordDocument {
    pub key: [u8; 4],
    pub value: [u8; 4],
}

/// One authoritative cell-store leaf.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CellStoreDocument {
    pub block: u8,
    pub source: u8,
    pub destination: u8,
    pub level: f32,
    pub pan: f32,
    pub flags: f32,
    pub materialised: bool,
}

/// One host-only channel field, keyed by its wire address.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostFieldDocument {
    pub block: u8,
    pub channel: u8,
    pub property: u16,
    pub value: f32,
}

/// One channel link leaf, including hidden sides.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LinkLeafDocument {
    pub block: u8,
    pub channel: u8,
    pub joined: bool,
}

/// One committed block-5 slot buffer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Block5Document {
    pub base: u16,
    pub slot: u16,
    pub bytes: [u8; 32],
}

/// One private preset-pool entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PresetDocument {
    pub family: u8,
    pub slot: u8,
    pub property: u16,
    pub value: f32,
}

/// One remembered preset-menu selection: the zero-based slot last
/// applied to one channel in one value list. `sub` is 0 for Recall
/// and 1 for Factory; Save and Rename carry no selection. The
/// selection is TCS-state law (STATE-SPEC §2): every GUI highlights
/// the same pick, across restarts and across clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetSelectionDocument {
    pub family: u8,
    pub sub: u8,
    pub block: u8,
    pub channel: usize,
    pub slot: usize,
}

/// One channel's controller-visibility mask: `block` is 0 input,
/// 1 playback, 2 output; `mask` is the 10-bit leaf-`0x31` mask
/// (default all bits set, so only non-default entries are stored).
/// The mask is TCS-state: the Channel Layout dialog edits it in
/// any GUI, and every executor filters by it (CONTROLLER-SPEC
/// §9.1). A snapshot recall never carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibilityDocument {
    pub block: u8,
    pub channel: usize,
    pub mask: u16,
}

/// Control Room runtime values that are served records but not model fields.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RuntimeDocument {
    #[serde(default)]
    pub ext_in_on: bool,
    #[serde(default)]
    pub ext_in_source: Option<u32>,
    #[serde(default)]
    pub ext_in_gain: f32,
    #[serde(default)]
    pub pfl_mode: bool,
    #[serde(default)]
    pub pfl_exclusive: bool,
    /// Virtual 5.1 PipeWire sink request (bridge owned by TCS).
    #[serde(default)]
    pub surround_51: bool,
}

/// Serde default for a flag that is on unless a document says otherwise.
fn default_true() -> bool {
    true
}

/// One channel in a group membership, by stable identity.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupMemberDocument {
    pub family: u8,
    pub port: u16,
    pub lane: u16,
}

/// One group's membership and enable flag.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupDocument {
    pub kind: u8,
    pub group: u8,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub members: Vec<GroupMemberDocument>,
}

/// One channel's hide state in a stored layout slot.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LayoutMemberDocument {
    pub family: u8,
    pub port: u16,
    pub lane: u16,
    pub hide: f32,
}

/// One stored layout slot: the hide state of every member channel.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LayoutDocument {
    pub slot: u8,
    #[serde(default)]
    pub members: Vec<LayoutMemberDocument>,
}

/// The typed host stores.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HostDocument {
    #[serde(default)]
    pub cells: Vec<CellStoreDocument>,
    #[serde(default)]
    pub host_fields: Vec<HostFieldDocument>,
    #[serde(default)]
    pub link_leaves: Vec<LinkLeafDocument>,
    #[serde(default)]
    pub block5: Vec<Block5Document>,
    #[serde(default)]
    pub presets: Vec<PresetDocument>,
    /// The last preset applied per (family, list, channel), so the
    /// reopened preset list highlights it on every client.
    #[serde(default)]
    pub preset_selected: Vec<PresetSelectionDocument>,
    /// Per-channel controller-visibility masks (non-default
    /// entries only). Empty until first published by a GUI.
    #[serde(default)]
    pub channel_visibility: Vec<VisibilityDocument>,
    /// Whether any GUI has published a visibility document. Until
    /// then the status plane carries no mask key and a linked GUI
    /// keeps (and seeds from) its local masks; once published,
    /// even an empty document is authoritative.
    #[serde(default)]
    pub channel_visibility_published: bool,
    #[serde(default)]
    pub opaque: Vec<RecordDocument>,
    #[serde(default)]
    pub runtime: RuntimeDocument,
    /// Host group memberships and enable flags.
    #[serde(default)]
    pub groups: Vec<GroupDocument>,
    /// The six layout slots and their stored hide state.
    #[serde(default)]
    pub layouts: Vec<LayoutDocument>,
    /// The shift-click global fader group.
    #[serde(default)]
    pub global_fader_members: Vec<GroupMemberDocument>,
    #[serde(default)]
    pub global_fader_enabled: bool,
    /// Block-3 0x000f, the Free FaderGroup flag.
    #[serde(default)]
    pub free_fader: bool,
    /// The Mute Global master (block-3 0x0001): enable flag. The member
    /// list records the derived selections at snapshot time; the
    /// selections themselves restore from the carried channel Mute
    /// fields. Engaged by default, including for a document written
    /// before the master was persisted.
    #[serde(default = "default_true")]
    pub global_mute_enabled: bool,
    #[serde(default)]
    pub global_mute_members: Vec<GroupMemberDocument>,
    /// The Solo Global master (block-3 0x0002).
    #[serde(default = "default_true")]
    pub global_solo_enabled: bool,
    #[serde(default)]
    pub global_solo_members: Vec<GroupMemberDocument>,
    #[serde(default)]
    pub sequence: u32,
    /// State for channels and destinations that are absent from the current
    /// configuration.  It is a sparse mixer document and is never served.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<serde_json::Value>,
    /// The eight Remote snapshot slots.  Each entry is a complete
    /// live-state document encoded with its own snapshot slots emptied,
    /// or an empty byte string for a slot that was never stored.
    #[serde(default)]
    pub snapshots: Vec<Vec<u8>>,
    /// The one-based snapshot slot last recalled, served as block-3
    /// property `0x0000`.  Zero means no recall since the state was built.
    #[serde(default)]
    pub snapshot_current: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub schema_version: u32,
    pub profile: ProfileDocument,
    pub configuration: ConfigurationDocument,
    /// The typed mixer state.
    pub mixer: serde_json::Value,
    /// The typed host stores, from schema 2.
    #[serde(default)]
    pub host: Option<HostDocument>,
    /// The default baseline version the sparse mixer was encoded against.
    #[serde(default)]
    pub defaults_version: u32,
    /// The served record order.  The Remote client builds its channel list
    /// from it.
    pub record_order: Vec<[u8; 4]>,
    pub device_observation: Option<DeviceObservation>,
    /// The schema-1 migration carrier.  It is not written by the current
    /// encoder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_records: Option<Vec<RecordDocument>>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// What a load found.
#[derive(Clone, Debug)]
pub struct Parsed {
    /// The schema version, or zero for a legacy record blob.
    pub schema_version: u32,
    /// The device model the document was written for.
    pub profile_model: Option<String>,
    /// The typed mixer, from schema 2.
    pub mixer: Option<MixerState>,
    /// The typed host stores, from schema 2.
    pub host: Option<HostDocument>,
    /// The default baseline version, or zero for a full document.
    pub defaults_version: u32,
    /// The served record order.
    pub record_order: Vec<Key>,
    /// The migration records from schema 1 or a legacy blob.
    pub legacy_records: Vec<Record>,
}

impl Parsed {
    pub fn typed(&self) -> bool {
        self.mixer.is_some() && self.host.is_some()
    }
}

/// One owned live-state snapshot.
///
/// Building the snapshot reads the model and host stores.  Encoding it to
/// JSON is a separate step, so a save can release the backend lock before the
/// document is serialized.
pub enum Snapshot {
    /// A typed snapshot encoded by [`encode_snapshot`].
    Typed(TypedSnapshot),
    /// An already-encoded document from a backend without typed state.
    Bytes(Vec<u8>),
}

/// The owned data of one typed snapshot.
pub struct TypedSnapshot {
    profile: ProfileDocument,
    configuration: ConfigurationDocument,
    mixer: MixerState,
    host: HostDocument,
    record_order: Vec<Key>,
}

/// Build a typed snapshot from the live model and host stores.
pub fn snapshot<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    mixer: MixerState,
    host: HostDocument,
    record_order: Vec<Key>,
) -> Snapshot {
    let settings = device.settings();
    Snapshot::Typed(TypedSnapshot {
        profile: ProfileDocument {
            model: profile.model.to_string(),
            capability_version: CAPABILITY_VERSION,
        },
        configuration: ConfigurationDocument {
            sample_rate: settings.sample_rate,
            clock_source: settings.clock_source.clone(),
            pitch_percent: settings.pitch_percent,
        },
        mixer,
        host,
        record_order,
    })
}

/// Encode one snapshot into the live-state document bytes.
pub fn encode_snapshot(snapshot: Snapshot) -> Vec<u8> {
    match snapshot {
        Snapshot::Bytes(bytes) => bytes,
        Snapshot::Typed(snapshot) => {
            let document = Document {
                schema_version: SCHEMA_VERSION,
                profile: snapshot.profile,
                configuration: snapshot.configuration,
                mixer: mixer_document(&snapshot.mixer),
                host: Some(snapshot.host),
                defaults_version: crate::mixer_projection::DEFAULTS_VERSION,
                record_order: snapshot.record_order,
                device_observation: None,
                host_records: None,
                extra: BTreeMap::new(),
            };
            serde_json::to_vec(&document)
                .expect("the live-state document is serializable")
        }
    }
}

/// Build the typed document from the current device, profile, mixer and host
/// stores.
pub fn encode<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    mixer: &MixerState,
    host: HostDocument,
    record_order: &[Key],
) -> Vec<u8> {
    encode_snapshot(snapshot(
        device,
        profile,
        mixer.clone(),
        host,
        record_order.to_vec(),
    ))
}

/// Parse a typed document or accept a legacy record blob.
pub fn parse(data: &[u8]) -> Result<Parsed, String> {
    if data.first() != Some(&b'{') {
        return Ok(Parsed {
            schema_version: 0,
            profile_model: None,
            mixer: None,
            host: None,
            defaults_version: 0,
            record_order: Vec::new(),
            legacy_records: decode_records(data),
        });
    }
    let document: Document = serde_json::from_slice(data)
        .map_err(|error| format!("typed live state is not valid JSON: {error}"))?;
    let record_order = document.record_order.iter().copied().collect();
    let defaults_version = document.defaults_version;
    let profile_model = Some(document.profile.model.clone());
    if defaults_version > crate::mixer_projection::DEFAULTS_VERSION {
        return Err(format!(
            "unsupported defaults version {defaults_version} (current {})",
            crate::mixer_projection::DEFAULTS_VERSION
        ));
    }
    match document.schema_version {
        1 => {
            let records = document
                .host_records
                .ok_or_else(|| "schema-1 document has no host records".to_string())?;
            Ok(Parsed {
                schema_version: 1,
                profile_model: profile_model.clone(),
                mixer: None,
                host: None,
                defaults_version: 0,
                record_order,
                legacy_records: records
                    .iter()
                    .map(|record| (record.key, record.value))
                    .collect(),
            })
        }
        2 | 3 => {
            let host = document
                .host
                .ok_or_else(|| "typed document has no host section".to_string())?;
            let mixer_document: MixerDocument = serde_json::from_value(document.mixer)
                .map_err(|error| format!("typed mixer is not valid: {error}"))?;
            Ok(Parsed {
                schema_version: document.schema_version,
                profile_model,
                mixer: Some(mixer_state(mixer_document)?),
                host: Some(host),
                defaults_version,
                record_order,
                legacy_records: Vec::new(),
            })
        }
        version => Err(format!(
            "unsupported live-state schema version {version} (current {SCHEMA_VERSION})"
        )),
    }
}

fn mixer_document(mixer: &MixerState) -> serde_json::Value {
    let channels = mixer
        .channels
        .iter()
        .filter_map(|(id, state)| {
            let document = sparse_channel_document(id.family, state);
            if document.fields.is_empty() {
                None
            } else {
                Some((channel_key(*id), document))
            }
        })
        .collect();
    let cells = mixer
        .cells
        .iter()
        .filter(|((_, destination), cell)| {
            matches!(destination, Destination::Main)
                || !crate::mixer_projection::cell_is_default(cell)
        })
        .map(|((source, destination), cell)| cell_document(*source, *destination, cell))
        .collect();
    let paths = mixer
        .monitor
        .paths
        .iter()
        .map(|(path, state)| path_document(*path, state))
        .collect();
    serde_json::to_value(MixerDocument {
        channels,
        cells,
        monitor: MonitorDocument {
            paths,
            global: channel_document(&mixer.monitor.global),
        },
        settings: channel_document(&mixer.settings),
    })
    .expect("the mixer document is serializable")
}

/// Encode one mixer as the sparse persistence document.
pub fn encode_mixer(mixer: &MixerState) -> serde_json::Value {
    mixer_document(mixer)
}

/// Decode one sparse mixer document.
pub fn decode_mixer(value: serde_json::Value) -> Result<MixerState, String> {
    let document: MixerDocument = serde_json::from_value(value)
        .map_err(|error| format!("retained mixer is not valid: {error}"))?;
    mixer_state(document)
}

#[derive(Serialize, Deserialize)]
struct MixerDocument {
    channels: BTreeMap<String, ChannelDocument>,
    cells: Vec<CellDocument>,
    monitor: MonitorDocument,
    settings: ChannelDocument,
}

#[derive(Serialize, Deserialize)]
struct ChannelDocument {
    fields: BTreeMap<String, FieldDocument>,
}

#[derive(Serialize, Deserialize)]
struct FieldDocument {
    value: ValueDocument,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum ValueDocument {
    Bool(bool),
    Number(f32),
    Text(String),
    Flags(u32),
}

#[derive(Serialize, Deserialize)]
struct CellDocument {
    source: ChannelKeyDocument,
    destination: DestinationDocument,
    level: FieldDocument,
    pan: FieldDocument,
    flags: FieldDocument,
}

#[derive(Serialize, Deserialize)]
struct ChannelKeyDocument {
    family: String,
    port: u16,
    lane: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DestinationDocument {
    Main,
    Output { channel: ChannelKeyDocument },
}

#[derive(Serialize, Deserialize)]
struct MonitorDocument {
    paths: Vec<PathDocument>,
    global: ChannelDocument,
}

#[derive(Serialize, Deserialize)]
struct PathDocument {
    kind: String,
    index: u16,
    fields: BTreeMap<String, FieldDocument>,
}

fn channel_document(state: &ChannelState) -> ChannelDocument {
    ChannelDocument {
        fields: state
            .fields
            .iter()
            .map(|(field, value)| (field_key(*field), field_document(value)))
            .collect(),
    }
}

/// A channel document with every field at its default omitted.
///
/// A hazard field is always stored, even when it equals the default.  The
/// document then carries an explicit value, and the reader never invents a
/// hazard default.
fn sparse_channel_document(family: Family, state: &ChannelState) -> ChannelDocument {
    ChannelDocument {
        fields: state
            .fields
            .iter()
            .filter(|(field, value)| {
                crate::mixer_model::hazard(**field) != crate::mixer_model::Hazard::None
                    || crate::mixer_projection::channel_default(family, **field).as_ref()
                        != Some(&value.value)
            })
            .map(|(field, value)| (field_key(*field), field_document(value)))
            .collect(),
    }
}

fn field_document(field: &FieldValue) -> FieldDocument {
    FieldDocument {
        value: match &field.value {
            Value::Bool(value) => ValueDocument::Bool(*value),
            Value::Number(value) => ValueDocument::Number(*value),
            Value::Text(value) => ValueDocument::Text(value.clone()),
            Value::Flags(value) => ValueDocument::Flags(value.bits()),
        },
    }
}

fn cell_document(source: Source, destination: Destination, cell: &CellState) -> CellDocument {
    CellDocument {
        source: source_document(source),
        destination: destination_document(destination),
        level: field_document(&cell.level),
        pan: field_document(&cell.pan),
        flags: field_document(&cell.flags),
    }
}

fn source_document(source: Source) -> ChannelKeyDocument {
    match source {
        Source::Channel(id) => channel_id_document(id),
    }
}

fn destination_document(destination: Destination) -> DestinationDocument {
    match destination {
        Destination::Main => DestinationDocument::Main,
        Destination::Output(id) => DestinationDocument::Output {
            channel: channel_id_document(id),
        },
    }
}

fn channel_id_document(id: ChannelId) -> ChannelKeyDocument {
    ChannelKeyDocument {
        family: family_key(id.family).to_string(),
        port: id.port.0,
        lane: id.lane,
    }
}

fn path_document(path: PathId, state: &ChannelState) -> PathDocument {
    PathDocument {
        kind: path_kind_key(path.kind).to_string(),
        index: path.index,
        fields: state
            .fields
            .iter()
            .map(|(field, value)| (field_key(*field), field_document(value)))
            .collect(),
    }
}

fn mixer_state(document: MixerDocument) -> Result<MixerState, String> {
    let mut state = MixerState::default();
    for (key, channel) in document.channels {
        let id = channel_id_from_key(&key)
            .ok_or_else(|| format!("typed mixer has an invalid channel key {key}"))?;
        state.channels.insert(id, channel_state(channel)?);
    }
    for cell in document.cells {
        let source = source_from_document(cell.source)?;
        let destination = destination_from_document(cell.destination)?;
        state.cells.insert(
            (source, destination),
            CellState {
                level: field_value(cell.level)?,
                pan: field_value(cell.pan)?,
                flags: field_value(cell.flags)?,
            },
        );
    }
    for path in document.monitor.paths {
        let kind = path_kind_from_key(&path.kind)
            .ok_or_else(|| format!("typed mixer has an invalid monitor path {}", path.kind))?;
        state.monitor.paths.insert(
            PathId {
                kind,
                index: path.index,
            },
            channel_state(ChannelDocument {
                fields: path.fields,
            })?,
        );
    }
    state.monitor.global = channel_state(document.monitor.global)?;
    state.settings = channel_state(document.settings)?;
    Ok(state)
}

fn channel_state(document: ChannelDocument) -> Result<ChannelState, String> {
    let mut fields = BTreeMap::new();
    for (key, value) in document.fields {
        let field = field_from_key(&key)
            .ok_or_else(|| format!("typed mixer has an unknown field key {key}"))?;
        fields.insert(field, field_value(value)?);
    }
    Ok(ChannelState { fields })
}

fn field_value(document: FieldDocument) -> Result<FieldValue, String> {
    let value = match document.value {
        ValueDocument::Bool(value) => Value::Bool(value),
        ValueDocument::Number(value) => Value::Number(value),
        ValueDocument::Text(value) => Value::Text(value),
        ValueDocument::Flags(value) => Value::Flags(CellFlags::from_bits(value)),
    };
    // The metadata is derived from the registry and the profile.  The load
    // path re-projects the model after applying the saved values, so the
    // parsed metadata is transient.
    Ok(FieldValue {
        value,
        meta: ValueMeta::default(),
    })
}

fn source_from_document(document: ChannelKeyDocument) -> Result<Source, String> {
    Ok(Source::Channel(channel_id_from_document(document)?))
}

fn destination_from_document(document: DestinationDocument) -> Result<Destination, String> {
    match document {
        DestinationDocument::Main => Ok(Destination::Main),
        DestinationDocument::Output { channel } => {
            Ok(Destination::Output(channel_id_from_document(channel)?))
        }
    }
}

fn channel_id_from_document(document: ChannelKeyDocument) -> Result<ChannelId, String> {
    let family = family_from_key(&document.family)
        .ok_or_else(|| format!("typed mixer has an unknown family {}", document.family))?;
    Ok(ChannelId::new(family, document.port, document.lane))
}

fn channel_key(id: ChannelId) -> String {
    format!("{}:{}:{}", family_key(id.family), id.port.0, id.lane)
}

fn channel_id_from_key(key: &str) -> Option<ChannelId> {
    let mut parts = key.split(':');
    let family = family_from_key(parts.next()?)?;
    let port = parts.next()?.parse().ok()?;
    let lane = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(ChannelId::new(family, port, lane))
}

/// The stable persistence key of one field.
///
/// The snake-case enum name is stable and ASCII.  The registry's human-readable
/// name is not the persistence key.
fn field_key(id: FieldId) -> String {
    let debug = format!("{id:?}");
    let mut out = String::with_capacity(debug.len() + 4);
    for (index, ch) in debug.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn field_from_key(key: &str) -> Option<FieldId> {
    REGISTRY
        .iter()
        .find(|spec| field_key(spec.id) == key)
        .map(|spec| spec.id)
}

fn family_key(family: Family) -> &'static str {
    match family {
        Family::Input => "input",
        Family::Playback => "playback",
        Family::Output => "output",
    }
}

fn family_from_key(key: &str) -> Option<Family> {
    match key {
        "input" => Some(Family::Input),
        "playback" => Some(Family::Playback),
        "output" => Some(Family::Output),
        _ => None,
    }
}

fn path_kind_key(kind: MonitorPath) -> &'static str {
    match kind {
        MonitorPath::Main => "main",
        MonitorPath::MainB => "main_b",
        MonitorPath::Phones => "phones",
        MonitorPath::Other => "other",
    }
}

fn path_kind_from_key(key: &str) -> Option<MonitorPath> {
    match key {
        "main" => Some(MonitorPath::Main),
        "main_b" => Some(MonitorPath::MainB),
        "phones" => Some(MonitorPath::Phones),
        "other" => Some(MonitorPath::Other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_key_is_stable_snake_case() {
        assert_eq!(field_key(FieldId::Mute), "mute");
        assert_eq!(field_key(FieldId::MsCoding), "ms_coding");
        assert_eq!(field_key(FieldId::EqBand1Freq), "eq_band1_freq");
    }

    #[test]
    fn every_registry_field_key_is_unique_and_round_trips() {
        let mut keys = std::collections::BTreeSet::new();
        for spec in REGISTRY {
            let key = field_key(spec.id);
            assert!(keys.insert(key.clone()), "duplicate field key {key}");
            assert_eq!(field_from_key(&key), Some(spec.id));
        }
    }

    #[test]
    fn a_legacy_blob_is_accepted() {
        let records = vec![([0x02, 0, 0, 0x80], [0, 0, 0x80, 0x3f])];
        let blob = crate::record::encode_records(&records);
        let parsed = parse(&blob).expect("legacy blob");
        assert!(!parsed.typed());
        assert_eq!(parsed.legacy_records, records);
    }

    #[test]
    fn a_schema_two_field_document_ignores_its_derived_metadata() {
        let document = serde_json::json!({
            "schema_version": 2,
            "profile": { "model": "Fireface UCX", "capability_version": 1 },
            "configuration": { "sample_rate": 48000, "clock_source": "Internal", "pitch_percent": 0.0 },
            "mixer": {
                "channels": {
                    "input:0:0": {
                        "fields": {
                            "mute": {
                                "value": { "kind": "bool", "value": true },
                                "authority": "device",
                                "storage": "primary",
                                "persistence": "snapshot"
                            }
                        }
                    }
                },
                "cells": [],
                "monitor": { "paths": [], "global": { "fields": {} } },
                "settings": { "fields": {} }
            },
            "host": {},
            "record_order": [],
            "device_observation": null
        });
        let data = serde_json::to_vec(&document).unwrap();
        let parsed = parse(&data).expect("schema-2 document");
        assert_eq!(parsed.schema_version, 2);
        let mixer = parsed.mixer.expect("typed mixer");
        let id = ChannelId::new(Family::Input, 0, 0);
        assert_eq!(
            mixer
                .channels
                .get(&id)
                .expect("channel")
                .fields
                .get(&FieldId::Mute)
                .expect("mute")
                .value,
            Value::Bool(true)
        );
    }

    #[test]
    fn preset_selections_round_trip_and_default_empty() {
        let host = HostDocument {
            preset_selected: vec![PresetSelectionDocument {
                family: 0,
                sub: 1,
                block: 0,
                channel: 3,
                slot: 9,
            }],
            ..HostDocument::default()
        };
        let text = serde_json::to_string(&host).unwrap();
        let parsed: HostDocument = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.preset_selected, host.preset_selected);
        // A document written before selections existed: empty.
        let legacy: HostDocument = serde_json::from_str("{}").unwrap();
        assert!(legacy.preset_selected.is_empty());
    }

    #[test]
    fn an_unknown_defaults_version_is_rejected() {
        let document = serde_json::json!({
            "schema_version": 3,
            "profile": { "model": "Fireface UCX", "capability_version": 1 },
            "configuration": { "sample_rate": 48000, "clock_source": "Internal", "pitch_percent": 0.0 },
            "mixer": {},
            "host": {},
            "defaults_version": 3,
            "record_order": [],
            "device_observation": null
        });
        let data = serde_json::to_vec(&document).unwrap();
        assert!(parse(&data).is_err());
    }

    #[test]
    fn a_newer_schema_version_is_rejected() {
        let document = serde_json::json!({
            "schema_version": 4,
            "profile": { "model": "Fireface UCX", "capability_version": 1 },
            "configuration": { "sample_rate": 48000, "clock_source": "Internal", "pitch_percent": 0.0 },
            "mixer": {},
            "record_order": [],
            "device_observation": null
        });
        let data = serde_json::to_vec(&document).unwrap();
        assert!(parse(&data).is_err());
    }
}
