//! TotalControl link: the native TCS↔GUI client protocol (CLIENT-SPEC).
//!
//! Framing and record codecs shared by the server and every client.
//! The projection of served records to the typed mixer model lives in
//! [`project`].  Application code works with typed addresses and values;
//! this crate owns the wire encoding.

pub mod addressing;
pub mod client;
pub mod frame;
pub mod payload;
pub mod project;
pub mod record;
pub mod recorder;
pub mod unproject;

pub use client::{ClientEvent, Session};
pub use frame::{Frame, FrameError};
pub use payload::{Ack, AckOutcome, ActionRequest, ActionResult, DeviceIdentity, Event, Hello, HelloAck, MeterChannel, MeterFrame, UserInfo};
pub use record::{decode_records, encode_records, f32_value, value_f32, value_text, Key, Record, Value};

pub use recorder::{Recorder, RecorderAction};
