//! One Remote state record: a four-byte key and a four-byte value.
//!
//! The codec lives in `totalcontrol-link` so the Remote binding and the
//! native link share one implementation.  This module re-exports it
//! under the server's existing paths.

pub use totalcontrol_link::record::*;
