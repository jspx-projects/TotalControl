//! Typed live-state document and legacy migration.
//!
//! The document is the versioned persistence shape of the mixer model.  This
//! first implementation writes the typed mixer projection and keeps the
//! existing record set in a transitional `host_records` carrier.  The carrier
//! keeps the load lossless while the authoritative stores and typed host
//! sections are migrated one by one.
//!
//! A legacy record blob is accepted on load.  It is rewritten as a typed
//! document on the next save.  The record blob also remains a Remote export.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use totalcontrol_core::RmeDevice;

use crate::mixer_model::{
    Authority, CellState, ChannelId, ChannelState, Destination, Family, FieldId, FieldValue,
    MixerState, MonitorPath, PathId, Persistence, Source, Storage, Value,
};
use crate::mixer_profile::DeviceProfile;
use crate::record::{decode_records, Key, Record};

/// The current typed live-state schema version.
pub const SCHEMA_VERSION: u32 = 1;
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub schema_version: u32,
    pub profile: ProfileDocument,
    pub configuration: ConfigurationDocument,
    /// The typed mixer projection.  It is written now and becomes the load
    /// source when the typed host stores replace `host_records`.
    pub mixer: serde_json::Value,
    /// Transitional carrier for the existing record set.  It is lossless and
    /// will shrink as the stores move into typed sections.
    pub host_records: Vec<RecordDocument>,
    /// The served record order.  The Remote client builds its channel list
    /// from it.
    pub record_order: Vec<[u8; 4]>,
    pub device_observation: Option<DeviceObservation>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// What a load found.
#[derive(Clone, Debug)]
pub struct Parsed {
    /// The schema version, or zero for a legacy record blob.
    pub schema_version: u32,
    /// The records to apply.  For a typed document this is the transitional
    /// host-record carrier.
    pub records: Vec<Record>,
    /// The served record order, when the document carries one.
    pub record_order: Vec<Key>,
    /// Whether the input was a typed document.
    pub typed: bool,
}

/// Build the typed document from the current device, profile and state.
///
/// `host_records` is the current full record set, including private records.
/// It is the migration carrier; the typed mixer is written beside it.
pub fn encode<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    mixer: &MixerState,
    host_records: &[Record],
    record_order: &[Key],
) -> Vec<u8> {
    let settings = device.settings();
    let document = Document {
        schema_version: SCHEMA_VERSION,
        profile: ProfileDocument {
            model: profile.model.to_string(),
            capability_version: CAPABILITY_VERSION,
        },
        configuration: ConfigurationDocument {
            sample_rate: settings.sample_rate,
            clock_source: settings.clock_source.clone(),
            pitch_percent: settings.pitch_percent,
        },
        mixer: mixer_document(mixer),
        host_records: host_records
            .iter()
            .map(|(key, value)| RecordDocument {
                key: *key,
                value: *value,
            })
            .collect(),
        record_order: record_order.iter().copied().collect(),
        device_observation: None,
        extra: BTreeMap::new(),
    };
    serde_json::to_vec(&document).expect("the live-state document is serializable")
}

/// Parse a typed document or accept a legacy record blob.
pub fn parse(data: &[u8]) -> Result<Parsed, String> {
    if data.first() != Some(&b'{') {
        return Ok(Parsed {
            schema_version: 0,
            records: decode_records(data),
            record_order: Vec::new(),
            typed: false,
        });
    }
    let document: Document = serde_json::from_slice(data)
        .map_err(|error| format!("typed live state is not valid JSON: {error}"))?;
    if document.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "unsupported live-state schema version {} (current {})",
            document.schema_version, SCHEMA_VERSION
        ));
    }
    if !document.mixer.is_object() {
        return Err("typed live state has no mixer object".into());
    }
    if document.host_records.is_empty() {
        return Err(
            "typed live state has no host records; the typed load path is not implemented yet"
                .into(),
        );
    }
    Ok(Parsed {
        schema_version: document.schema_version,
        records: document
            .host_records
            .iter()
            .map(|record| (record.key, record.value))
            .collect(),
        record_order: document.record_order.iter().copied().collect(),
        typed: true,
    })
}

fn mixer_document(mixer: &MixerState) -> serde_json::Value {
    let channels = mixer
        .channels
        .iter()
        .map(|(id, state)| (channel_key(*id), channel_document(state)))
        .collect();
    let cells = mixer
        .cells
        .iter()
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

#[derive(Serialize)]
struct MixerDocument {
    channels: BTreeMap<String, ChannelDocument>,
    cells: Vec<CellDocument>,
    monitor: MonitorDocument,
    settings: ChannelDocument,
}

#[derive(Serialize)]
struct ChannelDocument {
    fields: BTreeMap<String, FieldDocument>,
}

#[derive(Serialize)]
struct FieldDocument {
    value: ValueDocument,
    authority: &'static str,
    storage: &'static str,
    persistence: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum ValueDocument {
    Bool(bool),
    Number(f32),
    Text(String),
    Flags(u32),
}

#[derive(Serialize)]
struct CellDocument {
    source: ChannelKeyDocument,
    destination: DestinationDocument,
    level: FieldDocument,
    pan: FieldDocument,
    flags: FieldDocument,
}

#[derive(Serialize)]
struct ChannelKeyDocument {
    family: &'static str,
    port: u16,
    lane: u16,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DestinationDocument {
    Main,
    Output { channel: ChannelKeyDocument },
}

#[derive(Serialize)]
struct MonitorDocument {
    paths: Vec<PathDocument>,
    global: ChannelDocument,
}

#[derive(Serialize)]
struct PathDocument {
    kind: &'static str,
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

fn field_document(field: &FieldValue) -> FieldDocument {
    FieldDocument {
        value: match &field.value {
            Value::Bool(value) => ValueDocument::Bool(*value),
            Value::Number(value) => ValueDocument::Number(*value),
            Value::Text(value) => ValueDocument::Text(value.clone()),
            Value::Flags(value) => ValueDocument::Flags(value.bits()),
        },
        authority: authority_key(field.meta.authority),
        storage: storage_key(field.meta.storage),
        persistence: persistence_key(field.meta.persistence),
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
        family: family_key(id.family),
        port: id.port.0,
        lane: id.lane,
    }
}

fn path_document(path: PathId, state: &ChannelState) -> PathDocument {
    PathDocument {
        kind: path_kind_key(path.kind),
        index: path.index,
        fields: state
            .fields
            .iter()
            .map(|(field, value)| (field_key(*field), field_document(value)))
            .collect(),
    }
}

fn channel_key(id: ChannelId) -> String {
    format!("{}:{}:{}", family_key(id.family), id.port.0, id.lane)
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

fn family_key(family: Family) -> &'static str {
    match family {
        Family::Input => "input",
        Family::Playback => "playback",
        Family::Output => "output",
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

fn authority_key(authority: Authority) -> &'static str {
    match authority {
        Authority::Device => "device",
        Authority::Host => "host",
        Authority::Derived => "derived",
        Authority::None => "none",
    }
}

fn storage_key(storage: Storage) -> &'static str {
    match storage {
        Storage::Primary => "primary",
        Storage::MirroredCache => "mirrored_cache",
        Storage::Transient => "transient",
    }
}

fn persistence_key(persistence: Persistence) -> &'static str {
    match persistence {
        Persistence::Snapshot => "snapshot",
        Persistence::Reset => "reset",
        Persistence::Device => "device",
        Persistence::Never => "never",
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
    fn a_legacy_blob_is_accepted() {
        let records = vec![([0x02, 0, 0, 0x80], [0, 0, 0x80, 0x3f])];
        let blob = crate::record::encode_records(&records);
        let parsed = parse(&blob).expect("legacy blob");
        assert!(!parsed.typed);
        assert_eq!(parsed.records, records);
    }

    #[test]
    fn a_newer_schema_version_is_rejected() {
        let document = serde_json::json!({
            "schema_version": 2,
            "profile": { "model": "Fireface UCX", "capability_version": 1 },
            "configuration": { "sample_rate": 48000, "clock_source": "Internal", "pitch_percent": 0.0 },
            "mixer": {},
            "host_records": [{ "key": [2, 0, 0, 128], "value": [0, 0, 128, 63] }],
            "record_order": [[2, 0, 0, 128]],
            "device_observation": null
        });
        let data = serde_json::to_vec(&document).unwrap();
        assert!(parse(&data).is_err());
    }
}
