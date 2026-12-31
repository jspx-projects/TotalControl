//! Link payloads: JSON for the control plane, records and fixed binary
//! layouts for the state and telemetry planes (CLIENT-SPEC §2, §4, §7).

use serde::{Deserialize, Serialize};

use crate::record::{decode_records, encode_records, Record};

pub const VERSION_MAJOR: u32 = 1;
pub const VERSION_MINOR: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub version_major: u32,
    pub version_minor: u32,
    pub client_name: String,
    pub client_version: String,
    /// Stable for the life of one client process.  Command deduplication
    /// keys on (instance id, command id).
    pub instance_id: String,
    /// User name for a non-loopback TCP session.  Absent on Unix and
    /// loopback sessions, which carry the local user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// Resume cursor: epoch and revision the client holds.
    pub epoch: u64,
    pub revision: u64,
    pub meter_hz: u32,
    pub dialog_capable: bool,
}

impl Hello {
    pub fn new(instance_id: String) -> Self {
        Hello {
            version_major: VERSION_MAJOR,
            version_minor: VERSION_MINOR,
            client_name: "TotalControl GUI".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            instance_id,
            user_name: None,
            epoch: 0,
            revision: 0,
            meter_hz: 15,
            dialog_capable: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub model: String,
    pub serial: String,
    /// True for the synthetic mock unit TCS can serve in place of
    /// hardware. Older peers omit it; it then reads as false.
    #[serde(default)]
    pub mock: bool,
    /// True when the unit is present but its driver ABI cannot serve
    /// this build. Older peers omit it; it then reads as false.
    #[serde(default)]
    pub incompatible: bool,
    /// The core profile id label (`ProfileId::label`) of the unit.
    /// The canonical model name cannot distinguish the transport
    /// personalities that share one model name. Older peers omit it;
    /// it then reads as `None` and classification falls back to the
    /// model name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    /// The unit's firmware version, as the device reports it. Only the
    /// served identity carries it; presence-list entries and older
    /// peers omit it and it reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<u32>,
    /// The unit's hardware-revision word (register `0x1c` reply).
    /// Only the served identity carries it; presence-list entries
    /// and older peers omit it and it reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_revision: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInfo {
    pub name: String,
    /// `full`, `view-only`, or `scoped`.
    pub rights: String,
    /// Scope pair indices for a scoped user.  Empty otherwise.
    #[serde(default)]
    pub scope_pairs: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloAck {
    pub version_major: u32,
    pub version_minor: u32,
    pub session_id: u64,
    pub epoch: u64,
    pub revision: u64,
    pub device: DeviceIdentity,
    pub present_units: Vec<DeviceIdentity>,
    /// The endpoint TCS serves on this host, for display. Empty
    /// when the peer predates it.
    #[serde(default)]
    pub endpoint: String,
    /// Device profile capabilities (channel topology, supported controls).
    pub capabilities: serde_json::Value,
    pub user_name: String,
    pub rights: String,
    #[serde(default)]
    pub scope_pairs: Vec<u32>,
    /// The full user list, present for a full session only.  Never tokens.
    #[serde(default)]
    pub users: Vec<UserInfo>,
}

/// One named action request (CLIENT-SPEC §5).  `params` is the
/// action's typed parameter object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRequest {
    pub request_id: u64,
    pub name: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// The result payload of an action that returns data (scene export).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionResult {
    pub request_id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// Server challenge for TCP authentication (CLIENT-SPEC §2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthChallenge {
    pub nonce: String,
}

/// Client proof answer to one challenge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthProof {
    pub proof: String,
}

/// One settings-plane request (CLIENT-SPEC §9).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsRequest {
    pub request_id: u64,
    /// `get` or `set`.
    pub op: String,
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<serde_json::Value>,
}

/// The result of one settings-plane request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsResult {
    pub request_id: u64,
    pub op: String,
    pub page: String,
    pub ok: bool,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default)]
    pub errors: Vec<String>,
}

/// One dialog offer (CLIENT-SPEC §11).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogShow {
    pub id: u64,
    pub page: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

/// The user's answer to one dialog instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogAnswerMsg {
    pub id: u64,
    pub choice: String,
}

/// One dialog instance ended.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogClosedMsg {
    pub id: u64,
    /// `answered`, `superseded`, or `presenter_lost`.
    pub reason: String,
}

/// One `Ack` outcome (CLIENT-SPEC §5).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckOutcome {
    Applied,
    Refused,
    PartiallyApplied,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ack {
    /// The request id of the Set or Action this Ack answers.
    pub request_id: u64,
    pub outcome: AckOutcome,
    /// Session revision cursor after this outcome.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// `epoch_close`, `unit_changed`, `mismatch_pending`,
    /// `mismatch_resolved`, `sync_error`, `save_failed`,
    /// `server_stopping`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub detail: serde_json::Value,
}

/// Snapshot payload prefix: epoch, revision, then record bytes.
pub fn encode_snapshot_chunk(epoch: u64, revision: u64, records: &[Record]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + records.len() * 8);
    out.extend_from_slice(&epoch.to_le_bytes());
    out.extend_from_slice(&revision.to_le_bytes());
    out.extend_from_slice(&encode_records(records));
    out
}

pub fn decode_snapshot_chunk(payload: &[u8]) -> Option<(u64, u64, Vec<Record>)> {
    if payload.len() < 16 {
        return None;
    }
    let epoch = u64::from_le_bytes(payload[0..8].try_into().ok()?);
    let revision = u64::from_le_bytes(payload[8..16].try_into().ok()?);
    Some((epoch, revision, decode_records(&payload[16..])))
}

/// Delta payload: epoch, base revision, revision, origin, record bytes.
pub fn encode_delta(epoch: u64, base: u64, revision: u64, origin: u32, records: &[Record]) -> Vec<u8> {
    let mut out = Vec::with_capacity(28 + records.len() * 8);
    out.extend_from_slice(&epoch.to_le_bytes());
    out.extend_from_slice(&base.to_le_bytes());
    out.extend_from_slice(&revision.to_le_bytes());
    out.extend_from_slice(&origin.to_le_bytes());
    out.extend_from_slice(&encode_records(records));
    out
}

pub fn decode_delta(payload: &[u8]) -> Option<(u64, u64, u64, u32, Vec<Record>)> {
    if payload.len() < 28 {
        return None;
    }
    let epoch = u64::from_le_bytes(payload[0..8].try_into().ok()?);
    let base = u64::from_le_bytes(payload[8..16].try_into().ok()?);
    let revision = u64::from_le_bytes(payload[16..24].try_into().ok()?);
    let origin = u32::from_le_bytes(payload[24..28].try_into().ok()?);
    Some((epoch, base, revision, origin, decode_records(&payload[28..])))
}

/// Odd parity of a 16-bit value (REMOTE-PROTOCOL-SPEC §4.11).
fn parity(value: u16) -> u16 {
    (value.count_ones() & 1) as u16
}

/// The record group of a channel record (block constants as in the
/// Remote key formulas).
fn group(block: u8, channel: u8, property: u16) -> u16 {
    let constant = if block == 0 || block == 4 { 1 } else { 0 };
    constant ^ parity(channel as u16) ^ parity(property)
}

/// Encode one channel-block field write as a record.
/// Blocks: 0 input, 1 playback, 2 output.
pub fn channel_record(block: u8, channel: u8, property: u16, value: f32) -> Record {
    let element = (group(block, channel, property) << 15)
        | ((block as u16) << 12)
        | ((channel as u16) << 4);
    let mut key = [0u8; 4];
    key[0..2].copy_from_slice(&property.to_le_bytes());
    key[2..4].copy_from_slice(&element.to_le_bytes());
    (key, crate::record::f32_value(value))
}

/// Encode one output-fader field write as a record (block 4, bit 9).
/// The served state form carries destination byte 0.
pub fn fader_record(channel: u8, property: u8, value: f32) -> Record {
    let element = (group(4, channel, property as u16) << 15)
        | (4 << 12)
        | 0x0200
        | channel as u16;
    let mut key = [0u8; 4];
    key[0] = property;
    key[2..4].copy_from_slice(&element.to_le_bytes());
    (key, crate::record::f32_value(value))
}

/// Encode one mixer-cell level write as a record.
/// `dest_block` is the physical output block (0..18);
/// `src` is the mono source index within its block.
pub fn cell_level_record(dest_block: u8, src: u8, playback: bool, level_db: f32) -> Record {
    cell_record(dest_block, src, playback, 0, level_db)
}

/// Encode one block-3 (monitor/settings) field write as a record.
/// The record group follows the table index: group = 1 ^ parity(property).
pub fn block3_record(property: u16, value: f32) -> Record {
    let group = 1 ^ parity(property);
    let element = 0x3000u16 | (group << 15);
    let mut key = [0u8; 4];
    key[0..2].copy_from_slice(&property.to_le_bytes());
    key[2..4].copy_from_slice(&element.to_le_bytes());
    (key, crate::record::f32_value(value))
}

/// Encode one block-5 table record.  The record group follows the
/// table index: group = 1 ^ parity(property).
pub fn block5_record(property: u16, value: crate::record::Value) -> Record {
    let group = 1 ^ parity(property);
    let element = 0x5000u16 | (group << 15);
    let mut key = [0u8; 4];
    key[0..2].copy_from_slice(&property.to_le_bytes());
    key[2..4].copy_from_slice(&element.to_le_bytes());
    (key, value)
}

fn cell_record_dest(dest: u8, src: u8, playback: bool, field: u8, value: f32) -> Record {
    let source_block: u8 = if playback { 1 } else { 0 };
    let group_bit = (parity(src as u16) ^ parity(dest as u16) ^ source_block as u16 ^ parity(field as u16)) as u8;
    let kind = 0x40 | (group_bit << 7) | source_block;
    ([field, dest, src, kind], crate::record::f32_value(value))
}

/// Encode one mixer-cell field write as a record.
/// `field`: 0 level, 1 pan, 2 flags.
pub fn cell_record(dest_block: u8, src: u8, playback: bool, field: u8, value: f32) -> Record {
    cell_record_dest(2 + dest_block, src, playback, field, value)
}

/// Encode one Main-bus cell field write (destination 0).
pub fn main_cell_record(src: u8, playback: bool, field: u8, value: f32) -> Record {
    cell_record_dest(0, src, playback, field, value)
}

/// Encode one Main-bus cell level write, level in dB.
pub fn main_level_record(src: u8, playback: bool, level_db: f32) -> Record {
    main_cell_record(src, playback, 0, level_db)
}

/// Odd parity over a whole record key (REMOTE-PROTOCOL-SPEC §4.11).
pub fn key_parity_ok(key: &crate::record::Key) -> bool {
    key.iter().map(|b| b.count_ones()).sum::<u32>() % 2 == 1
}

/// One channel's meter values.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterChannel {
    pub rms_db: f32,
    pub peak_db: f32,
    pub over: bool,
}

/// A peak at or above this level (dBFS) is an overload when the device
/// carries no over feed of its own.  This is the one threshold every
/// meter producer shares: the server's meter words, the GUI client's
/// meter frame and the fader's direct-mode fallback all read it here.
pub const OVR_PEAK_DB: f32 = -0.1;

/// The over flag for one meter channel: the device's own over when it
/// carries one, otherwise the shared peak threshold above.  A backend
/// with no over word reports `device_over == false`, so the peak law
/// decides; a backend with an over feed keeps its own gate.
pub fn meter_over(peak_db: f32, device_over: bool) -> bool {
    device_over || peak_db >= OVR_PEAK_DB
}

/// Meter frame payload: epoch, sequence, count, then per channel
/// RMS f32, peak f32, over u8.  Channel order is inputs, playbacks,
/// outputs, then the two FX buses (CLIENT-SPEC §7).
///
/// After the standard channels the frame may carry a second channel
/// list, `post_channels`: the same order read from the device's
/// post-effects meter taps (the GUI's Post FX meter switch).  It is
/// appended as a u16 count plus records and is absent when the device
/// has no post-effects tap.  Decoders of the older layout stop after
/// the standard channels and ignore the trailing records.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterFrame {
    pub epoch: u64,
    pub seq: u64,
    pub channels: Vec<MeterChannel>,
    /// Post-effects tap channels, same order as `channels`.  Empty
    /// when the backend supplies no post-effects tap.
    pub post_channels: Vec<MeterChannel>,
}

fn push_channel(out: &mut Vec<u8>, ch: &MeterChannel) {
    out.extend_from_slice(&ch.rms_db.to_le_bytes());
    out.extend_from_slice(&ch.peak_db.to_le_bytes());
    out.push(ch.over as u8);
}

fn read_channel(payload: &[u8], at: usize) -> Option<MeterChannel> {
    Some(MeterChannel {
        rms_db: f32::from_le_bytes(payload.get(at..at + 4)?.try_into().ok()?),
        peak_db: f32::from_le_bytes(payload.get(at + 4..at + 8)?.try_into().ok()?),
        over: payload.get(at + 8).copied()? != 0,
    })
}

impl MeterFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(20 + (self.channels.len() + self.post_channels.len()) * 9);
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&(self.channels.len() as u16).to_le_bytes());
        for ch in &self.channels {
            push_channel(&mut out, ch);
        }
        out.extend_from_slice(&(self.post_channels.len() as u16).to_le_bytes());
        for ch in &self.post_channels {
            push_channel(&mut out, ch);
        }
        out
    }

    pub fn decode(payload: &[u8]) -> Option<MeterFrame> {
        if payload.len() < 18 {
            return None;
        }
        let epoch = u64::from_le_bytes(payload[0..8].try_into().ok()?);
        let seq = u64::from_le_bytes(payload[8..16].try_into().ok()?);
        let count = u16::from_le_bytes([payload[16], payload[17]]) as usize;
        if payload.len() < 18 + count * 9 {
            return None;
        }
        let mut channels = Vec::with_capacity(count);
        for i in 0..count {
            channels.push(read_channel(payload, 18 + i * 9)?);
        }
        let mut post_channels = Vec::new();
        let post_at = 18 + count * 9;
        // A frame without the trailing count (older layout) ends here.
        if payload.len() >= post_at + 2 {
            let post_count = u16::from_le_bytes([payload[post_at], payload[post_at + 1]]) as usize;
            if payload.len() >= post_at + 2 + post_count * 9 {
                for i in 0..post_count {
                    post_channels.push(read_channel(payload, post_at + 2 + i * 9)?);
                }
            }
        }
        Some(MeterFrame { epoch, seq, channels, post_channels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identity_incompatible_defaults_false_for_old_peers() {
        // E19 F9: an older TCS omits the flag; it must read compatible.
        let old: DeviceIdentity =
            serde_json::from_str(r#"{"model":"Fireface UCX","serial":"S1"}"#).unwrap();
        assert!(!old.incompatible);
        assert!(!old.mock);
        assert_eq!(old.profile_id, None);
        let flagged: DeviceIdentity = serde_json::from_str(
            r#"{"model":"Fireface UCX","serial":"S1","incompatible":true}"#,
        )
        .unwrap();
        assert!(flagged.incompatible);
    }

    #[test]
    fn every_profile_label_rides_the_identity() {
        for id in totalcontrol_core::profile::ProfileId::ALL {
            let identity = DeviceIdentity {
                model: "Fireface UCX".to_string(),
                serial: "S1".to_string(),
                mock: false,
                incompatible: false,
                profile_id: Some(id.label().to_string()),
                firmware: None,
                hardware_revision: None,
            };
            let text = serde_json::to_string(&identity).unwrap();
            let back: DeviceIdentity = serde_json::from_str(&text).unwrap();
            assert_eq!(back.profile_id.as_deref(), Some(id.label()), "{id:?}");
            assert_eq!(
                totalcontrol_core::profile::ProfileId::from_label(id.label()),
                Some(id),
                "{id:?}"
            );
        }
        assert_eq!(
            totalcontrol_core::profile::ProfileId::from_label("no_such_profile"),
            None
        );
    }

    #[test]
    fn hello_round_trips_through_json() {
        let hello = Hello::new("instance-1".into());
        let text = serde_json::to_string(&hello).unwrap();
        let back: Hello = serde_json::from_str(&text).unwrap();
        assert_eq!(back.instance_id, "instance-1");
        assert_eq!(back.meter_hz, 15);
    }

    #[test]
    fn hardware_revision_round_trips_and_defaults_to_none() {
        let identity = DeviceIdentity {
            model: "Fireface UCX".to_string(),
            serial: "S1".to_string(),
            mock: false,
            incompatible: false,
            profile_id: None,
            firmware: Some(138),
            hardware_revision: Some(0x0002_0003),
        };
        let text = serde_json::to_string(&identity).unwrap();
        let back: DeviceIdentity = serde_json::from_str(&text).unwrap();
        assert_eq!(back.hardware_revision, Some(0x0002_0003));
        // An older peer that omits the field reads as None.
        let old = r#"{"model":"Fireface UCX","serial":"S1","mock":false,"incompatible":false,"firmware":138}"#;
        let back: DeviceIdentity = serde_json::from_str(old).unwrap();
        assert_eq!(back.hardware_revision, None);
    }

    #[test]
    fn snapshot_chunk_round_trips() {
        let records = vec![([1, 2, 3, 4], [5, 6, 7, 8])];
        let bytes = encode_snapshot_chunk(3, 41, &records);
        assert_eq!(decode_snapshot_chunk(&bytes), Some((3, 41, records)));
    }

    #[test]
    fn delta_round_trips() {
        let records = vec![([9, 0, 0, 0xd0], crate::record::f32_value(7.0))];
        let bytes = encode_delta(1, 10, 11, 0, &records);
        assert_eq!(decode_delta(&bytes), Some((1, 10, 11, 0, records)));
    }

    #[test]
    fn meter_over_is_the_generic_peak_law_or_the_device_over() {
        // One law for every producer and every device: the frame's
        // own over, or a peak within 0.1 dB of full scale.
        assert!(meter_over(0.0, false));
        assert!(meter_over(OVR_PEAK_DB, false));
        assert!(!meter_over(OVR_PEAK_DB - 0.1, false));
        assert!(meter_over(-20.0, true));
        assert!(!meter_over(-200.0, false));
    }

    #[test]
    fn meter_frame_round_trips_and_rejects_short() {
        let frame = MeterFrame {
            epoch: 2,
            seq: 9,
            channels: vec![
                MeterChannel { rms_db: -6.0, peak_db: -1.0, over: true },
                MeterChannel::default(),
            ],
            post_channels: vec![MeterChannel { rms_db: -3.0, peak_db: -0.5, over: false }],
        };
        assert_eq!(MeterFrame::decode(&frame.encode()), Some(frame));
        assert_eq!(MeterFrame::decode(&[0u8; 10]), None);
    }

    #[test]
    fn meter_frame_old_layout_decodes_with_no_post_channels() {
        // The pre-extension layout ends after the standard channels.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&9u64.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&(-6.0f32).to_le_bytes());
        bytes.extend_from_slice(&(-1.0f32).to_le_bytes());
        bytes.push(1);
        let frame = MeterFrame::decode(&bytes).expect("old layout decodes");
        assert_eq!(frame.channels.len(), 1);
        assert!(frame.post_channels.is_empty());
        // Re-encoding appends the (empty) post count; decoding keeps
        // the standard channels untouched.
        let again = MeterFrame::decode(&frame.encode()).expect("re-encoded decodes");
        assert_eq!(again.channels, frame.channels);
        assert!(again.post_channels.is_empty());
    }
}


pub fn parse_hex(hex: &str) -> Vec<u8> {
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = char::from(pair[0]).to_digit(16).unwrap_or(0);
        let lo = char::from(pair[1]).to_digit(16).unwrap_or(0);
        out.push(((hi << 4) | lo) as u8);
    }
    out
}

/// HMAC proof under sha256(token) over the server nonce (hex).
pub fn auth_proof_for(token: &str, nonce: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Digest;
    let key = sha2::Sha256::digest(token.as_bytes());
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&key).expect("hmac key");
    mac.update(nonce);
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
