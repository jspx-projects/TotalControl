//! The device layer: the one place that owns the model and the meters.
//!
//! Every front-end reaches the device through this trait.  The first
//! implementation serves a captured blob; a later one wraps
//! `totalcontrol_core::RmeDevice`.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use crate::meter;
use crate::record::{decode_records, encode_records, Key, Record, Value};

/// The device behind the server.
pub trait Backend: Send {
    /// The complete state, as one blob of records.
    fn blob(&self) -> Vec<u8>;

    /// Apply records and return the ones that actually changed.
    fn apply(&mut self, records: &[Record]) -> Vec<Record>;

    /// Map a key the client sends onto the state key of the same parameter.
    ///
    /// The output fader is the one parameter whose client key differs from
    /// the state key; everything else is the identity.
    fn resolve(&self, key: Key) -> Key {
        key
    }

    /// Apply a client write, resolving each key first.
    fn apply_client(&mut self, records: &[Record]) -> Vec<Record> {
        let resolved: Vec<Record> = records
            .iter()
            .map(|(key, value)| (self.resolve(*key), *value))
            .collect();
        self.apply(&resolved)
    }

    /// The current meter words, one per slot.
    fn meters(&mut self) -> [u32; meter::SLOTS];
}

/// A backend that keeps the state in memory and serves what it is given.
///
/// It exists so the protocol can be exercised end to end before the device
/// layer is wired in, and it is the fixture for the tests.
pub struct BlobBackend {
    records: BTreeMap<Key, Value>,
}

impl BlobBackend {
    /// An empty model.
    pub fn empty() -> Self {
        Self {
            records: BTreeMap::new(),
        }
    }

    /// Load a state blob from disk.
    pub fn load(path: &Path) -> io::Result<Self> {
        let blob = std::fs::read(path)?;
        let mut records = BTreeMap::new();
        for (key, value) in decode_records(&blob) {
            records.insert(key, value);
        }
        Ok(Self { records })
    }

    /// The number of records held.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the model holds no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

impl Backend for BlobBackend {
    fn blob(&self) -> Vec<u8> {
        let records: Vec<Record> = self
            .records
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect();
        encode_records(&records)
    }

    fn apply(&mut self, records: &[Record]) -> Vec<Record> {
        let mut changed = Vec::new();
        for (key, value) in records {
            match self.records.get(key) {
                Some(current) if current == value => {}
                _ => {
                    self.records.insert(*key, *value);
                    changed.push((*key, *value));
                }
            }
        }
        changed
    }

    /// The client sends the output fader as `00 <channel + 2> <channel> 42`
    /// or `c2`; the state key of the same fader is `00 00 <channel> 42` or
    /// `c2`.  Match on the channel and let the group byte follow the record
    /// that exists.
    fn resolve(&self, key: Key) -> Key {
        if key[0] == 0 && key[1] != 0 && !self.records.contains_key(&key) {
            for kind in [0x42u8, 0xc2] {
                let candidate = [0, 0, key[2], kind];
                if self.records.contains_key(&candidate) {
                    return candidate;
                }
            }
        }
        key
    }

    fn meters(&mut self) -> [u32; meter::SLOTS] {
        [0; meter::SLOTS]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::f32_value;

    fn backend() -> BlobBackend {
        let mut backend = BlobBackend::empty();
        backend.apply(&[
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
            ([0x21, 0, 0, 0x30], f32_value(7.0)),
        ]);
        backend
    }

    #[test]
    fn apply_reports_only_real_changes() {
        let mut backend = backend();
        let changed = backend.apply(&[
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
            ([0x11, 0, 0, 0xb0], f32_value(4.0)),
        ]);
        assert_eq!(changed, vec![([0x11, 0, 0, 0xb0], f32_value(4.0))]);
    }

    #[test]
    fn blob_holds_every_record_in_key_order() {
        let backend = backend();
        let blob = backend.blob();
        assert_eq!(blob.len(), 16);
        let records = decode_records(&blob);
        assert_eq!(records[0].0, [0x11, 0, 0, 0xb0]);
        assert_eq!(records[1].0, [0x21, 0, 0, 0x30]);
    }

    #[test]
    fn a_new_key_is_added() {
        let mut backend = backend();
        let changed = backend.apply(&[([0x12, 0, 0, 0xb0], f32_value(5.0))]);
        assert_eq!(changed.len(), 1);
        assert_eq!(backend.len(), 3);
    }

    #[test]
    fn the_client_fader_key_maps_onto_the_state_key() {
        let mut backend = backend();
        backend.apply(&[([0, 0, 8, 0x42], f32_value(-6.0))]);
        // The client sends channel 8 as `00 0a 08 42`.
        let changed = backend.apply_client(&[([0, 0x0a, 8, 0x42], f32_value(-7.0))]);
        assert_eq!(changed, vec![([0, 0, 8, 0x42], f32_value(-7.0))]);
    }

    #[test]
    fn a_client_key_without_a_record_stays_as_it_is() {
        let backend = backend();
        let key = [0, 0x0a, 8, 0x42];
        assert_eq!(backend.resolve(key), key);
    }
}
