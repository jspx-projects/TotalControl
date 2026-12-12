//! One state record: a four-byte key and a four-byte value.
//!
//! The Remote state blob, the Remote set and delta frames, and the link
//! snapshot and delta payloads carry the same records, so one pair of
//! helpers serves every binding.

/// The key of one parameter.
pub type Key = [u8; 4];

/// The raw value of one parameter.  Most values are little-endian binary32.
pub type Value = [u8; 4];

/// One parameter: its key and its raw value.
pub type Record = (Key, Value);

/// The block-5 subcommand 0 record: the state-session id.
///
/// Its low 16 bits are the UDP session nonce.  A `?t=all` fetch allocates a
/// new id, so a new fetch starts a new client session.
pub const SESSION_ID_KEY: Key = [0x00, 0x00, 0x00, 0xd0];

/// The block-5 subcommand 9 record: the state sequence.
///
/// The value is a binary32 counter that advances on every parameter change.
pub const SEQUENCE_KEY: Key = [0x09, 0x00, 0x00, 0xd0];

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

/// Parse a key from eight hex digits, with optional `0x` prefix and
/// ` : - _` separators.
pub fn parse_key(text: &str) -> Result<Key, String> {
    let clean: String = text
        .trim()
        .trim_start_matches("0x")
        .chars()
        .filter(|ch| !matches!(ch, ' ' | ':' | '-' | '_'))
        .collect();
    if clean.len() != 8 {
        return Err(format!("key {text} is not 8 hex digits"));
    }
    let mut key = [0u8; 4];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&clean[index * 2..index * 2 + 2], 16)
            .map_err(|_| format!("key {text} is not hex"))?;
    }
    Ok(key)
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

    #[test]
    fn a_key_accepts_the_documented_spellings() {
        assert_eq!(parse_key("00000ec1").unwrap(), [0x00, 0x00, 0x0e, 0xc1]);
        assert_eq!(parse_key("0x00:0e:0c:c2").unwrap(), [0x00, 0x0e, 0x0c, 0xc2]);
        assert_eq!(parse_key("00 0e 0c c2").unwrap(), [0x00, 0x0e, 0x0c, 0xc2]);
        assert!(parse_key("0000").is_err());
        assert!(parse_key("zzzzzzzz").is_err());
    }
}
