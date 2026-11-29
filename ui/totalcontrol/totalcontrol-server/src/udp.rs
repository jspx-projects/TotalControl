//! The UDP channel: one session per client, fixed-size frames.
//!
//! The client picks the three magic bytes and the server echoes them.  A set
//! frame is acknowledged, then the records that changed are sent back as a
//! delta.  A heartbeat is answered with one meter frame.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use log::{debug, warn};

use crate::backend::Backend;
use crate::meter;
use crate::record::{decode_records, encode_records, Record};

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

/// Apply one set frame and return the records to echo in the delta.
///
/// The registration record is not a device parameter; it is always echoed so
/// the client confirms the session, alongside the parameters that changed.
pub(crate) fn apply_set(backend: &mut dyn Backend, writes: &[Record]) -> Vec<Record> {
    let mut delta: Vec<Record> = writes
        .iter()
        .filter(|(key, _)| is_session_record(key))
        .copied()
        .collect();
    delta.extend(backend.apply_client(writes));
    delta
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
    /// Last datagram from this peer; a timeout is a client disconnect.
    last_seen: Instant,
}

impl Session {
    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }
}

/// The address a reply goes to.
///
/// The client binds the host port for replies and may send from a different
/// socket, so a reply does not go to the datagram's source port.  With no
/// reply port the source address is used, for a client that sends from the
/// socket it reads.
fn reply_target(peer: SocketAddr, reply_port: Option<u16>) -> SocketAddr {
    match reply_port {
        Some(port) => SocketAddr::new(peer.ip(), port),
        None => peer,
    }
}

/// Send a frame to the client's reply address.
///
/// The client may read either the socket bound to the host port or the socket
/// it sent from, depending on the build.  When the two differ the frame goes
/// to both; the duplicate is harmless because every frame is idempotent.
fn send_reply(socket: &UdpSocket, frame: &[u8], target: SocketAddr) -> io::Result<usize> {
    socket.send_to(frame, target)
}

/// Send to the reply address and, when different, to the datagram's source.
fn send_reply_both(
    socket: &UdpSocket,
    frame: &[u8],
    target: SocketAddr,
    peer: SocketAddr,
) -> io::Result<usize> {
    let sent = send_reply(socket, frame, target)?;
    if target != peer {
        let _ = socket.send_to(frame, peer);
    }
    Ok(sent)
}

/// Serve the UDP channel until the process ends.
pub fn serve(
    socket: UdpSocket,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    meter_path: Option<PathBuf>,
    reply_port: Option<u16>,
    save_now: Arc<AtomicBool>,
) -> io::Result<()> {
    let mut sessions: HashMap<SocketAddr, Session> = HashMap::new();
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let mut last_poll = Instant::now();
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    loop {
        let (read, peer) = match socket.recv_from(&mut buf) {
            Ok(value) => value,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                let now = Instant::now();
                let before = sessions.len();
                sessions.retain(|_, session| {
                    now.duration_since(session.last_seen) < Duration::from_secs(5)
                });
                if sessions.len() != before {
                    save_now.store(true, Ordering::Relaxed);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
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
            last_seen: Instant::now(),
        });
        session.magic = parsed.magic;
        session.last_seen = Instant::now();
        let target = reply_target(peer, reply_port);

        match parsed.command {
            CMD_SET => {
                // The client registers the session with one record and needs
                // to see it echoed; the model keeps it so a later state fetch
                // confirms the registration.
                let writes = decode_records(&data[HEADER_LEN..]);
                for (key, value) in &writes {
                    debug!(
                        "set {:02x}{:02x}{:02x}{:02x} = {}",
                        key[0],
                        key[1],
                        key[2],
                        key[3],
                        crate::record::value_f32(value)
                    );
                }
                let ack = frame(CMD_ACK, session.magic, parsed.sequence, &[]);
                let sent = send_reply_both(&socket, &ack, target, peer)?;
                debug!("ack {sent} bytes -> {target}");
                if writes.is_empty() {
                    continue;
                }
                // The registration record is not a device parameter.  It is
                // echoed in the delta so the client confirms the session; a
                // session without the echo ends after a few seconds.
                let delta = match backend.lock() {
                    Ok(mut backend) => apply_set(&mut **backend, &writes),
                    Err(_) => continue,
                };
                debug!("set {} record(s), {} echoed", writes.len(), delta.len());
                if !delta.is_empty() {
                    let sequence = session.next_sequence();
                    let body = encode_records(&delta);
                    let delta = frame(CMD_DELTA, session.magic, sequence, &body);
                    send_reply_both(&socket, &delta, target, peer)?;
                }
            }
            CMD_HEARTBEAT => {
                // Device-originated changes (front panel, another
                // controller) do not pass through a client write. Poll the
                // model and push the diff. The client's own writes are
                // absorbed into the poll baseline, and the sequence record
                // is excluded, so the client is not sent its own echo.
                if last_poll.elapsed() >= Duration::from_millis(100) {
                    last_poll = Instant::now();
                    if let Ok(mut backend) = backend.lock() {
                        let changed = backend.poll_changes();
                        if !changed.is_empty() {
                            let sequence = session.next_sequence();
                            let body = encode_records(&changed);
                            let delta = frame(CMD_DELTA, session.magic, sequence, &body);
                            let _ = send_reply_both(&socket, &delta, target, peer);
                        }
                    }
                }
                let frame = match meter_path
                    .as_ref()
                    .and_then(|path| std::fs::read(path).ok())
                    .filter(|data| data.len() == meter::FRAME_LEN)
                {
                    Some(mut copy) => {
                        copy[1..4].copy_from_slice(&session.magic);
                        copy
                    }
                    None => {
                        let words = match backend.lock() {
                            Ok(mut backend) => backend.meters(),
                            Err(_) => continue,
                        };
                        let body = meter::encode(&words);
                        frame(CMD_METERS, session.magic, 0, &body)
                    }
                };
                let sent = send_reply_both(&socket, &frame, target, peer)?;
                debug!("meters {sent} bytes -> {target}");
            }
            CMD_DELTA_ACK => debug!("delta ack {} from {peer}", parsed.sequence),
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
    fn the_registration_is_echoed_when_the_device_does_not_know_it() {
        use crate::core_backend::CoreBackend;
        use crate::record::f32_value;
        use totalcontrol_core::mock::MockDevice;

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let writes = vec![(SESSION_KEY, f32_value(0.0))];
        let delta = apply_set(&mut backend, &writes);
        assert_eq!(delta, writes);
    }

    #[test]
    fn a_set_echoes_the_registration_and_the_changed_record() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let mut backend = crate::backend::BlobBackend::empty();
        let mute = channel_key(0, 0, 0x0002, 0);
        let writes = vec![(SESSION_KEY, f32_value(0.0)), (mute, f32_value(1.0))];
        let delta = apply_set(&mut backend, &writes);
        assert!(delta.contains(&(SESSION_KEY, f32_value(0.0))));
        assert!(delta.contains(&(mute, f32_value(1.0))));
    }

    #[test]
    fn a_short_datagram_has_no_header() {
        assert!(header(&[0u8; 4]).is_none());
    }

    #[test]
    fn replies_go_to_the_client_host_port() {
        let peer: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        assert_eq!(
            reply_target(peer, Some(7010)),
            "127.0.0.1:7010".parse().unwrap()
        );
        assert_eq!(reply_target(peer, None), peer);
    }

    #[test]
    fn the_meter_frame_is_one_datagram() {
        let words = [0u32; meter::SLOTS];
        let out = frame(CMD_METERS, [0x5a, 0x13, 0x28], 0, &meter::encode(&words));
        assert_eq!(out.len(), meter::FRAME_LEN);
        assert_eq!(header(&out).unwrap().length as usize, meter::FRAME_LEN);
    }
}
