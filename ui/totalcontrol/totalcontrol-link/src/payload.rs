//! Link payloads: JSON for the control plane, records and fixed binary
//! layouts for the state and telemetry planes (CLIENT-SPEC §2, §4, §7).

use serde::{Deserialize, Serialize};

use crate::record::{decode_records, encode_records, Record};

pub const VERSION_MAJOR: u32 = 1;
pub const VERSION_MINOR: u32 = 0;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub model: String,
    pub serial: String,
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

/// One channel's meter values.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterChannel {
    pub rms_db: f32,
    pub peak_db: f32,
    pub over: bool,
}

/// Meter frame payload: epoch, sequence, count, then per channel
/// RMS f32, peak f32, over u8.  Channel order is inputs, playbacks,
/// outputs, then the two FX buses (CLIENT-SPEC §7).
#[derive(Debug, Clone, PartialEq)]
pub struct MeterFrame {
    pub epoch: u64,
    pub seq: u64,
    pub channels: Vec<MeterChannel>,
}

impl MeterFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(18 + self.channels.len() * 9);
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&(self.channels.len() as u16).to_le_bytes());
        for ch in &self.channels {
            out.extend_from_slice(&ch.rms_db.to_le_bytes());
            out.extend_from_slice(&ch.peak_db.to_le_bytes());
            out.push(ch.over as u8);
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
            let at = 18 + i * 9;
            channels.push(MeterChannel {
                rms_db: f32::from_le_bytes(payload[at..at + 4].try_into().ok()?),
                peak_db: f32::from_le_bytes(payload[at + 4..at + 8].try_into().ok()?),
                over: payload[at + 8] != 0,
            });
        }
        Some(MeterFrame { epoch, seq, channels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_round_trips_through_json() {
        let hello = Hello::new("instance-1".into());
        let text = serde_json::to_string(&hello).unwrap();
        let back: Hello = serde_json::from_str(&text).unwrap();
        assert_eq!(back.instance_id, "instance-1");
        assert_eq!(back.meter_hz, 15);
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
    fn meter_frame_round_trips_and_rejects_short() {
        let frame = MeterFrame {
            epoch: 2,
            seq: 9,
            channels: vec![
                MeterChannel { rms_db: -6.0, peak_db: -1.0, over: true },
                MeterChannel::default(),
            ],
        };
        assert_eq!(MeterFrame::decode(&frame.encode()), Some(frame));
        assert_eq!(MeterFrame::decode(&[0u8; 10]), None);
    }
}
