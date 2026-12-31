//! Userspace Fireface UC/UCX control backend over `snd-hwdep`.
//!
//! The kernel driver is a transport core.  This module is the device model:
//! it speaks the UC vendor-request protocol and the UCX IF1 register
//! protocol, decodes meters, and implements [`crate::device::RmeDevice`].
//!
//! See `docs/PROTOCOL-COMPLETE.md` and `docs/HWDEP-ABI.md`.

pub mod abi;
pub(crate) mod control_worker;
pub mod descriptors;
pub mod device;
pub mod dump;
pub mod hwdep;
pub mod models;
pub mod packed;
pub mod packed_device;
pub mod protocol;
pub mod settings;

pub use device::{ControlTransport, DeviceIdentity, DeviceInfo, Fireface, Model, ReadableState};
pub use dump::{DecodedDump, DecodedWord, DumpGroup, FieldLabel, UcxDump};
pub use hwdep::{class_compliant_cards, enumerate, ClassCompliantCard, Direction, Event, Hwdep};
pub use models::{profile_for_personality, Personality};
pub use packed_device::{FakePackedTransport, PackedFireface, PackedTransport};
#[cfg(feature = "alsa")]
pub use packed_device::Packed;
pub use settings::ChannelSettings;
