//! The device backend: `totalcontrol-core` behind the server's trait.
//!
//! The state blob is serialized from the live model, so one model serves the
//! Remote client today and the native front-ends later.

use std::io;

use totalcontrol_core::{mock::MockDevice, ChannelId, RmeDevice};

use crate::backend::Backend;
use crate::meter;
use crate::record::{decode_records, encode_records, f32_value, Record, SEQUENCE_KEY};
use crate::serialize;

/// A backend over a device that implements [`RmeDevice`].
pub struct CoreBackend<D: RmeDevice + Send> {
    device: D,
    /// Records the serializer does not produce yet, taken from a profile of
    /// the same unit (block 5 and the Control Room).  They are static per
    /// device.
    extra: Vec<Record>,
    /// The sequence record the client uses to detect a state change.
    sequence: u32,
}

/// The device a server run opens.
pub enum Device {
    /// An in-memory UCX, for development and the parity tests.
    Mock(MockDevice),
    /// A Fireface on the kernel hwdep transport.
    #[cfg(feature = "alsa")]
    Fireface(totalcontrol_core::fireface::Fireface),
}

impl Device {
    /// Open the device named on the command line.
    pub fn open(kind: &str) -> io::Result<Self> {
        match kind {
            "mock" | "ucx" => MockDevice::open_ucx()
                .map(Device::Mock)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string())),
            #[cfg(feature = "alsa")]
            "fireface" => totalcontrol_core::fireface::Fireface::open()
                .map(Device::Fireface)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string())),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown device {other}"),
            )),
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
            Device::Fireface(device) => Box::new(CoreBackend::new(device).with_extra(extra)),
        }
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    /// Wrap an open device.
    pub fn new(device: D) -> Self {
        Self {
            device,
            extra: Vec::new(),
            sequence: 1,
        }
    }

    /// Add records that the serializer does not yet produce.
    pub fn with_extra(mut self, extra: Vec<Record>) -> Self {
        self.extra = extra;
        self
    }

    /// The device model.
    pub fn device(&self) -> &D {
        &self.device
    }
}

impl<D: RmeDevice + Send> Backend for CoreBackend<D> {
    fn blob(&self) -> Vec<u8> {
        let mut records = decode_records(&serialize::serialize(&self.device));
        records.push((SEQUENCE_KEY, f32_value(self.sequence as f32)));
        let present: std::collections::HashSet<[u8; 4]> =
            records.iter().map(|(key, _)| *key).collect();
        for (key, value) in &self.extra {
            if !present.contains(key) {
                records.push((*key, *value));
            }
        }
        records.sort_by(|a, b| a.0.cmp(&b.0));
        encode_records(&records)
    }

    fn apply(&mut self, records: &[Record]) -> Vec<Record> {
        let mut changed = Vec::new();
        for (key, value) in records {
            if self.write(*key, *value) {
                changed.push((*key, *value));
            }
        }
        if !changed.is_empty() {
            self.sequence = self.sequence.wrapping_add(1);
        }
        changed
    }

    fn meters(&mut self) -> [u32; meter::SLOTS] {
        let mut words = [0u32; meter::SLOTS];
        if let Some(levels) = self.device.meters() {
            for (slot, level) in levels.iter().take(20).enumerate() {
                words[slot] = meter::word(linear_to_db(*level));
            }
        }
        words
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    /// Apply one record to the device.  Returns whether the parameter was
    /// understood.
    fn write(&mut self, key: crate::record::Key, value: crate::record::Value) -> bool {
        use crate::record::value_f32;

        let property = key[0] as u16 | (key[1] as u16) << 8;
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let kind = key[3] & 0x7f;
        let number = value_f32(&value);

        if kind == 0x42 {
            let channel = (element & 0xff) as usize;
            match property {
                0 => {
                    let _ =
                        self.device
                            .set_volume(ChannelId::Output(channel), 0, db_to_linear(number));
                    true
                }
                1 => {
                    let _ = self.device.set_pan(
                        ChannelId::Output(channel),
                        0,
                        (number * 100.0).clamp(-100.0, 100.0) as i8,
                    );
                    true
                }
                _ => false,
            }
        } else if kind == 0x40 {
            let source = (element & 0xff) as usize;
            let dest = (property >> 8) as usize;
            let field = property & 0xff;
            let Some(channel) = self.source(source) else {
                return false;
            };
            match field {
                0 => {
                    let _ = self
                        .device
                        .set_matrix_cell(channel, dest, db_to_linear(number));
                    true
                }
                1 => {
                    let _ = self.device.set_pair_block_balance(
                        channel,
                        dest,
                        (number * 100.0).clamp(-100.0, 100.0) as i8,
                    );
                    true
                }
                _ => false,
            }
        } else {
            let block = ((element >> 12) & 0x7) as u8;
            let channel = ((element >> 4) & 0xff) as usize;
            let Some(id) = self.channel(block, channel) else {
                return false;
            };
            match (block, property) {
                (_, 0x0002) => {
                    let _ = self.device.set_mute(id, number >= 0.5);
                    true
                }
                _ => false,
            }
        }
    }

    /// The channel id of a source index in the mixer.
    fn source(&self, index: usize) -> Option<ChannelId> {
        let inputs = self.device.inputs().len();
        if index < inputs {
            Some(ChannelId::Input(index))
        } else if index - inputs < self.device.playbacks().len() {
            Some(ChannelId::Playback(index - inputs))
        } else {
            None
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

/// A dB value as linear gain; the off sentinel is silence.
pub fn db_to_linear(db: f32) -> f32 {
    if db <= -300.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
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

    #[test]
    fn the_mock_backend_serves_a_blob() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let blob = backend.blob();
        let records = decode_records(&blob);
        assert!(records.len() > 100, "{} records", records.len());
        assert_eq!(blob.len(), records.len() * 8);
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
    fn a_fader_record_reaches_the_device() {
        use crate::record::f32_value;
        use crate::state_map::fader_key;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let key = fader_key(0, 0);
        backend.apply(&[(key, f32_value(-6.0))]);
        let volume = backend.device().outputs()[0].volume;
        assert!((volume - 0.501).abs() < 0.01, "{volume}");
    }

    #[test]
    fn an_unknown_record_changes_nothing() {
        use crate::record::f32_value;
        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let changed = backend.apply(&[([0x09, 0x09, 0x09, 0x09], f32_value(1.0))]);
        assert!(changed.is_empty());
    }

    #[test]
    fn an_unknown_device_is_rejected() {
        assert!(Device::open("nonexistent").is_err());
    }
}
