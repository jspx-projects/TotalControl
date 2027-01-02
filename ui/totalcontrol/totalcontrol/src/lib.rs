//! `totalcontrol-server` — the headless device model and its bindings.
//!
//! The server owns the state and the meters.  Front-ends are bindings on top:
//! the Remote client reads the state over HTTP and writes parameters over
//! UDP, and later OSC and MIDI use the same model.  The device layer is a
//! trait, so the same server runs against a captured blob today and a real
//! unit later.

pub mod audio_path_service;
pub mod audio_perf;
/// The shared controller engine lives in core; these re-exports keep
/// the historical crate paths for the surface code.
pub use totalcontrol_core::controllers;
pub mod host_settings;
pub use totalcontrol_core::controllers::mackie;
pub mod osc;
pub mod osc_feedback;
pub mod surfaces;
pub mod osc_global;
pub use totalcontrol_core::controllers::osc_rme;
pub mod surface_msg;
pub mod backend;
pub mod core_backend;
pub mod device_gate;
pub mod driver_map;
pub mod groups;
pub mod http;
pub mod link;
pub mod live_state;
pub mod meter;
pub mod mismatch;
pub mod mixer_model;
pub mod mixer_profile;
pub mod mixer_projection;
pub mod record;
pub mod remote_client;
pub mod remote_session;
pub mod remote_map;
pub mod reset_action;
pub mod reset_defaults;
pub mod reset_ops;
pub mod serialize;
pub mod settings;
pub mod state_map;
pub mod tcs_settings;
pub mod udp;
pub mod write_plan;
