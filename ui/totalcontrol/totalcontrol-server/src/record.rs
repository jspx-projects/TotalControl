//! One Remote state record: a four-byte key and a four-byte value.
//!
//! The state blob and the UDP set and delta frames carry the same records in
//! the same order, so one pair of helpers serves all three.

/// The key of one parameter.
pub type Key = [u8; 4];

/// The raw value of one parameter.  Most values are little-endian binary32.
pub type Value = [u8; 4];

/// One parameter: its key and its raw value.
pub type Record = (Key, Value);

/// The sequence record the client uses to detect a state change.
pub const SEQUENCE_KEY: Key = [0x00, 0x00, 0x00, 0xd0];

/// Bytes in one record.
pub const RECORD_LEN: usize = 8;

/// Split a payload of records.  A trailing partial record is ignored.
pub fn decode_records(body: &[u8]) -> Vec<Record> {
    let mut out = Vec::with_capacity(body.len() / RECORD_LEN);
    for chunk in body.chunks_exact(RECORD_LEN) {
        let mut key = [0u8; 4];
        let mut value = [0u8; 4];
        key.copy_from_slice(&chunk[..4]);
        value.copy_from_slice(&chunk[4..]);
        out.push((key, value));
    }
    out
}

/// Join records into one payload.
pub fn encode_records(records: &[Record]) -> Vec<u8> {
    let mut out = Vec::with_capacity(records.len() * RECORD_LEN);
    for (key, value) in records {
        out.extend_from_slice(key);
        out.extend_from_slice(value);
    }
    out
}

/// Read a binary32 value.
pub fn value_f32(value: &Value) -> f32 {
    f32::from_le_bytes(*value)
}

/// Write a binary32 value.
pub fn f32_value(number: f32) -> Value {
    number.to_le_bytes()
}

/// The value of a property key, as the four ASCII bytes it carries.
pub fn value_text(value: &Value) -> String {
    value
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let records = vec![
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
            ([0x12, 0, 0, 0xb0], f32_value(5.0)),
        ];
        let body = encode_records(&records);
        assert_eq!(body.len(), 16);
        assert_eq!(decode_records(&body), records);
    }

    #[test]
    fn partial_record_is_dropped() {
        assert_eq!(decode_records(&[0u8; 9]).len(), 1);
        assert!(decode_records(&[0u8; 7]).is_empty());
    }

    #[test]
    fn text_stops_at_the_padding() {
        assert_eq!(value_text(b"Mix\0"), "Mix");
    }
}
