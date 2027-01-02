//! Generic controller surfaces: one engine, data-only definition files.
//!
//! A controller is described by a JSON definition (`map.rs`), found through
//! the search order of `load.rs`, run by the shared engine (`engine.rs`).
//! Mackie Control is the first shipped definition. The format and the engine
//! contract are `docs/spec/TOTALCONTROL-CONTROLLER-SPEC.md`.
//!
//! This module is the one implementation both executors run: the TCS
//! surfaces for unit-attached controllers and the GUI for host-attached
//! ones. The engine emits [`message::SurfaceMessage`]; each executor
//! converts it into its own message type.

pub mod discover;
pub mod engine;
pub mod expr;
pub mod load;
pub mod mackie;
pub mod map;
pub mod message;
pub mod osc_rme;
pub mod settings;
pub mod strip_filter;

#[cfg(test)]
mod parity;
