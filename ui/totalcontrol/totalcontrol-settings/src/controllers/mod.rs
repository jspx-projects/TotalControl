//! Controller definitions and USB MIDI port discovery, shared with the
//! mixer UI.  The settings dialog reads and edits the same definition files
//! and device choices; the running surface stays with whichever process owns
//! the mixer.

pub mod discover;
pub mod expr;
pub mod load;
pub mod map;
