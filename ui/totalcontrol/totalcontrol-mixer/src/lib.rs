//! The pure TotalControl mixer model.
//!
//! This crate owns the device-independent mixer vocabulary, the canonical
//! `MixerState` types and the law application point. It has no device, audio,
//! protocol or persistence dependency. The server adapts it to the device and
//! the protocol maps.

pub mod laws;
pub mod model;

pub use model::*;
