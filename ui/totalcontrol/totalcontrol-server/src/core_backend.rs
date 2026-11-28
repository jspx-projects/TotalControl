//! The device backend: `totalcontrol-core` behind the server's trait.
//!
//! The state blob is serialized from the live model, so one model serves the
//! Remote client today and the native front-ends later.

use std::io;

use totalcontrol_core::{mock::MockDevice, RmeDevice};

use crate::backend::Backend;
use crate::meter;
use crate::record::Record;
use crate::serialize;

/// A backend over a device that implements [`RmeDevice`].
pub struct CoreBackend<D: RmeDevice + Send> {
    device: D,
}

/// The device a server run opens.
pub enum Device {
    /// An in-memory UCX, for development and the parity tests.
    Mock(MockDevice),
}

impl Device {
    /// Open the device named on the command line.
    pub fn open(kind: &str) -> io::Result<Self> {
        match kind {
            "mock" | "ucx" => MockDevice::open_ucx()
                .map(Device::Mock)
                .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string())),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown device {other}"),
            )),
        }
    }

    /// The model behind the device.
    pub fn backend(self) -> Box<dyn Backend> {
        match self {
            Device::Mock(device) => Box::new(CoreBackend::new(device)),
        }
    }
}

impl<D: RmeDevice + Send> CoreBackend<D> {
    /// Wrap an open device.
    pub fn new(device: D) -> Self {
        Self { device }
    }

    /// The device model.
    pub fn device(&self) -> &D {
        &self.device
    }
}

impl<D: RmeDevice + Send> Backend for CoreBackend<D> {
    fn blob(&self) -> Vec<u8> {
        serialize::serialize(&self.device)
    }

    fn apply(&mut self, _records: &[Record]) -> Vec<Record> {
        // Writes are the next slice: each record maps onto a device setter.
        Vec::new()
    }

    fn meters(&mut self) -> [u32; meter::SLOTS] {
        [0; meter::SLOTS]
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
    fn an_unknown_device_is_rejected() {
        assert!(Device::open("nonexistent").is_err());
    }
}
