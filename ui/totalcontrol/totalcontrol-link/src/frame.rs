//! Link framing: one fixed header and one payload per frame.
//!
//! Header, little-endian, 20 bytes:
//! magic `TCL0`, kind u16, flags u16, payload length u32,
//! frame sequence u32, reserved u32 (zero).
//! The frame sequence orders frames on one connection.
//! It is neither the state revision nor the meter sequence.

use std::io::{Read, Write};

pub const MAGIC: [u8; 4] = *b"TCL0";
pub const HEADER_LEN: usize = 20;
/// Maximum payload of one frame (CLIENT-SPEC §2).
pub const MAX_PAYLOAD: u32 = 1024 * 1024;
/// Maximum payload of one snapshot chunk (CLIENT-SPEC §2).
pub const MAX_SNAPSHOT_PAYLOAD: usize = 256 * 1024;

pub const KIND_HELLO: u16 = 1;
pub const KIND_HELLO_ACK: u16 = 2;
pub const KIND_SNAPSHOT: u16 = 3;
pub const KIND_DELTA: u16 = 4;
pub const KIND_SET: u16 = 5;
pub const KIND_SET_BATCH: u16 = 6;
pub const KIND_ACTION: u16 = 7;
pub const KIND_ACK: u16 = 8;
pub const KIND_EVENT: u16 = 9;
pub const KIND_METERS: u16 = 10;
pub const KIND_RESYNC: u16 = 11;
pub const KIND_PING: u16 = 12;
pub const KIND_PONG: u16 = 13;
pub const KIND_ERROR: u16 = 16;
pub const KIND_ACTION_RESULT: u16 = 17;
pub const KIND_SETTINGS: u16 = 18;
pub const KIND_SETTINGS_RESULT: u16 = 19;
pub const KIND_DIALOG_SHOW: u16 = 20;
pub const KIND_DIALOG_ACCEPT: u16 = 21;
pub const KIND_DIALOG_DECLINE: u16 = 22;
pub const KIND_DIALOG_ANSWER: u16 = 23;
pub const KIND_DIALOG_CLOSED: u16 = 24;
pub const KIND_ENGINE_STATUS: u16 = 25;
pub const KIND_LOG: u16 = 26;
pub const KIND_AUTH_CHALLENGE: u16 = 27;
pub const KIND_AUTH_PROOF: u16 = 28;

/// Flag: more snapshot chunks follow.
pub const FLAG_MORE: u16 = 0x0001;

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub kind: u16,
    pub flags: u16,
    pub seq: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug)]
pub enum FrameError {
    Io(std::io::Error),
    BadMagic,
    PayloadTooLarge(u32),
    Closed,
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Io(e) => write!(f, "link io: {e}"),
            FrameError::BadMagic => write!(f, "link frame: bad magic"),
            FrameError::PayloadTooLarge(n) => write!(f, "link frame: payload {n} exceeds the maximum"),
            FrameError::Closed => write!(f, "link closed"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<std::io::Error> for FrameError {
    fn from(e: std::io::Error) -> Self {
        FrameError::Io(e)
    }
}

pub fn encode(frame: &Frame, out: &mut Vec<u8>) {
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&frame.kind.to_le_bytes());
    out.extend_from_slice(&frame.flags.to_le_bytes());
    out.extend_from_slice(&(frame.payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&frame.seq.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&frame.payload);
}

pub fn write_frame<W: Write>(w: &mut W, frame: &Frame) -> Result<(), FrameError> {
    let mut buf = Vec::with_capacity(HEADER_LEN + frame.payload.len());
    encode(frame, &mut buf);
    w.write_all(&buf)?;
    w.flush()?;
    Ok(())
}

/// Read one frame.  A clean end of stream before the header is `Closed`.
pub fn read_frame<R: Read>(r: &mut R) -> Result<Frame, FrameError> {
    let mut header = [0u8; HEADER_LEN];
    match r.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(FrameError::Closed);
        }
        Err(e) => return Err(FrameError::Io(e)),
    }
    if header[..4] != MAGIC {
        return Err(FrameError::BadMagic);
    }
    let kind = u16::from_le_bytes([header[4], header[5]]);
    let flags = u16::from_le_bytes([header[6], header[7]]);
    let len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let seq = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
    if len > MAX_PAYLOAD {
        return Err(FrameError::PayloadTooLarge(len));
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload)?;
    Ok(Frame { kind, flags, seq, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(frame: &Frame) -> Frame {
        let mut buf = Vec::new();
        encode(frame, &mut buf);
        let mut slice: &[u8] = &buf;
        read_frame(&mut slice).unwrap()
    }

    #[test]
    fn frame_round_trips() {
        let frame = Frame { kind: KIND_DELTA, flags: FLAG_MORE, seq: 42, payload: vec![1, 2, 3] };
        assert_eq!(roundtrip(&frame), frame);
    }

    #[test]
    fn empty_payload_round_trips() {
        let frame = Frame { kind: KIND_PING, flags: 0, seq: 0, payload: Vec::new() };
        assert_eq!(roundtrip(&frame), frame);
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut buf = Vec::new();
        encode(&Frame { kind: KIND_PING, flags: 0, seq: 0, payload: vec![] }, &mut buf);
        buf[0] = b'X';
        let mut slice: &[u8] = &buf;
        assert!(matches!(read_frame(&mut slice), Err(FrameError::BadMagic)));
    }

    #[test]
    fn over_length_is_rejected_before_allocating() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&KIND_SNAPSHOT.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        let mut slice: &[u8] = &buf;
        assert!(matches!(read_frame(&mut slice), Err(FrameError::PayloadTooLarge(_))));
    }

    #[test]
    fn empty_stream_is_closed() {
        let mut slice: &[u8] = &[];
        assert!(matches!(read_frame(&mut slice), Err(FrameError::Closed)));
    }
}
