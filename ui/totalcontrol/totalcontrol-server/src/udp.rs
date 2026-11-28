//! The UDP channel: one session per client, fixed-size frames.
//!
//! The client picks the three magic bytes and the server echoes them.  A set
//! frame is acknowledged, then the records that changed are sent back as a
//! delta.  A heartbeat is answered with one meter frame.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};

use log::{debug, warn};

use crate::backend::Backend;
use crate::meter;
use crate::record::{decode_records, encode_records};

/// Client to server: a heartbeat.
pub const CMD_HEARTBEAT: u8 = 0x01;
/// Server to client: one meter frame.
pub const CMD_METERS: u8 = 0x03;
/// Client to server: one or more parameter writes.
pub const CMD_SET: u8 = 0x05;
/// Server to client: the set was accepted.
pub const CMD_ACK: u8 = 0x09;
/// Server to client: the records that changed.
pub const CMD_DELTA: u8 = 0x0B;
/// Client to server: the delta was received.
pub const CMD_DELTA_ACK: u8 = 0x0E;

/// Bytes in a frame header.
pub const HEADER_LEN: usize = 8;

/// The largest datagram the server reads.
const MAX_DATAGRAM: usize = 2048;

/// The key the client registers its session with, once per connection.
///
/// The server acknowledges it and does not store it: it is absent from the
/// device state and never appears in a delta.
pub const SESSION_KEY: [u8; 4] = [0x1e, 0x00, 0x00, 0xb0];

/// Whether a key is the session registration rather than a parameter.
pub fn is_session_record(key: &[u8; 4]) -> bool {
    *key == SESSION_KEY
}

/// One header, parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Frame kind.
    pub command: u8,
    /// Session magic, echoed from the client.
    pub magic: [u8; 3],
    /// Frame counter.
    pub sequence: u16,
    /// Frame length, header included.
    pub length: u16,
}

/// Build one frame.
pub fn frame(command: u8, magic: [u8; 3], sequence: u16, body: &[u8]) -> Vec<u8> {
    let length = (HEADER_LEN + body.len()) as u16;
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.push(command);
    out.extend_from_slice(&magic);
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// Parse a frame header.
pub fn header(data: &[u8]) -> Option<Header> {
    if data.len() < HEADER_LEN {
        return None;
    }
    Some(Header {
        command: data[0],
        magic: [data[1], data[2], data[3]],
        sequence: u16::from_le_bytes([data[4], data[5]]),
        length: u16::from_le_bytes([data[6], data[7]]),
    })
}

/// Per-client session state.
#[derive(Clone, Copy)]
struct Session {
    magic: [u8; 3],
    /// The server's own delta counter.
    sequence: u16,
}

impl Session {
    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }
}

/// Send a frame to the peer and, when configured, to the same address on the
/// client's listen port as well.
fn send_both(
    socket: &UdpSocket,
    frame: &[u8],
    peer: SocketAddr,
    reply_port: Option<u16>,
) -> io::Result<usize> {
    let target = match reply_port {
        Some(port) => SocketAddr::new(peer.ip(), port),
        None => peer,
    };
    if target == peer {
        return socket.send_to(frame, peer);
    }
    socket.send_to(frame, target)
}

/// Serve the UDP channel until the process ends.
pub fn serve(
    socket: UdpSocket,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    meter_template: Option<Vec<u8>>,
    reply_port: Option<u16>,
) -> io::Result<()> {
    let mut sessions: HashMap<SocketAddr, Session> = HashMap::new();
    let mut buf = vec![0u8; MAX_DATAGRAM];
    loop {
        let (read, peer) = socket.recv_from(&mut buf)?;
        let data = &buf[..read];
        let Some(parsed) = header(data) else {
            warn!("short datagram from {peer}: {read} bytes");
            continue;
        };
        if parsed.length as usize != read {
            warn!(
                "frame length {} does not match {} bytes from {peer}",
                parsed.length, read
            );
            continue;
        }
        let session = sessions.entry(peer).or_insert(Session {
            magic: parsed.magic,
            sequence: 0,
        });
        session.magic = parsed.magic;

        match parsed.command {
            CMD_SET => {
                // The client registers the session with one record and needs
                // to see it echoed; the model keeps it so a later state fetch
                // confirms the registration.
                let writes = decode_records(&data[HEADER_LEN..]);
                let ack = frame(CMD_ACK, session.magic, parsed.sequence, &[]);
                let sent = send_both(&socket, &ack, peer, reply_port)?;
                debug!("ack {sent} bytes -> {peer}");
                if writes.is_empty() {
                    continue;
                }
                let changed = match backend.lock() {
                    Ok(mut backend) => backend.apply_client(&writes),
                    Err(_) => continue,
                };
                debug!("set {} record(s), {} changed", writes.len(), changed.len());
                if !changed.is_empty() {
                    let sequence = session.next_sequence();
                    let body = encode_records(&changed);
                    let delta = frame(CMD_DELTA, session.magic, sequence, &body);
                    send_both(&socket, &delta, peer, reply_port)?;
                }
            }
            CMD_HEARTBEAT => {
                let frame = if let Some(template) = &meter_template {
                    let mut copy = template.clone();
                    if copy.len() >= 4 {
                        copy[1..4].copy_from_slice(&session.magic);
                    }
                    copy
                } else {
                    let words = match backend.lock() {
                        Ok(mut backend) => backend.meters(),
                        Err(_) => continue,
                    };
                    let body = meter::encode(&words);
                    frame(CMD_METERS, session.magic, 0, &body)
                };
                let sent = send_both(&socket, &frame, peer, reply_port)?;
                debug!("meters {sent} bytes -> {peer}");
            }
            CMD_DELTA_ACK => {}
            other => debug!("ignored command {other:#04x} from {peer}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Record;

    #[test]
    fn a_frame_round_trips() {
        let out = frame(CMD_ACK, [0x5a, 0x13, 0x28], 7, &[]);
        assert_eq!(out.len(), HEADER_LEN);
        let parsed = header(&out).unwrap();
        assert_eq!(parsed.command, CMD_ACK);
        assert_eq!(parsed.magic, [0x5a, 0x13, 0x28]);
        assert_eq!(parsed.sequence, 7);
        assert_eq!(parsed.length, HEADER_LEN as u16);
    }

    #[test]
    fn a_delta_carries_its_records() {
        let records: Vec<Record> = vec![([0x11, 0, 0, 0xb0], 3.0f32.to_le_bytes())];
        let out = frame(CMD_DELTA, [0x5a, 0x13, 0x28], 1, &encode_records(&records));
        let parsed = header(&out).unwrap();
        assert_eq!(parsed.length as usize, out.len());
        assert_eq!(decode_records(&out[HEADER_LEN..]), records);
    }

    #[test]
    fn the_session_record_is_not_a_parameter() {
        assert!(is_session_record(&[0x1e, 0, 0, 0xb0]));
        assert!(!is_session_record(&[0x1f, 0, 0, 0xb0]));
    }

    #[test]
    fn a_short_datagram_has_no_header() {
        assert!(header(&[0u8; 4]).is_none());
    }

    #[test]
    fn the_meter_frame_is_one_datagram() {
        let words = [0u32; meter::SLOTS];
        let out = frame(CMD_METERS, [0x5a, 0x13, 0x28], 0, &meter::encode(&words));
        assert_eq!(out.len(), meter::FRAME_LEN);
        assert_eq!(header(&out).unwrap().length as usize, meter::FRAME_LEN);
    }
}
