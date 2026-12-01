//! The UDP channel: one session per client, fixed-size frames.
//!
//! The client picks the three magic bytes and the server echoes them.  A set
//! frame is acknowledged, then the records that changed are sent back as a
//! delta.  A heartbeat is answered with one meter frame.

use std::collections::{BTreeMap, HashMap, VecDeque};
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
/// Client to server: retransmit of the pending set.
pub const CMD_SET_RETRY: u8 = 0x07;
/// Server to client: the set was accepted.
pub const CMD_ACK: u8 = 0x09;
/// Server to client: the records that changed.
pub const CMD_DELTA: u8 = 0x0B;
/// Server to client: retransmit of the pending delta.
pub const CMD_DELTA_RETRY: u8 = 0x0D;
/// Client to server: the delta was received.
pub const CMD_DELTA_ACK: u8 = 0x0E;
/// Server to client: the session is closed.
pub const CMD_SESSION_CLOSE: u8 = 0x11;

/// Bytes in a frame header.
pub const HEADER_LEN: usize = 8;

/// The largest datagram the server reads.
///
/// A Remote set frame can carry the whole state in one datagram: the measured
/// host accepted 2000 records, 16008 bytes including the header.  The frame
/// length field is 16 bits, so the receive buffer covers the largest frame the
/// protocol can express.
const MAX_DATAGRAM: usize = u16::MAX as usize;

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
    let model: Vec<Record> = writes
        .iter()
        .filter(|(key, _)| !is_session_record(key))
        .copied()
        .collect();
    delta.extend(backend.apply_client(&model));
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

/// How long a delta waits for its acknowledgement before a retransmit.
const DELTA_RETRY_AFTER: Duration = Duration::from_millis(150);
/// How many times a delta is retransmitted before the session is closed.
const DELTA_RETRY_MAX: u16 = 15;
/// How many unacknowledged deltas one session keeps.
const DELTA_QUEUE_MAX: usize = 32;

/// One delta waiting for its `0x0e` acknowledgement.
struct PendingDelta {
    sequence: u16,
    body: Vec<u8>,
    sent_at: Instant,
    retries: u16,
}

/// Per-client session state.
struct Session {
    magic: [u8; 3],
    /// The server's own delta counter.
    sequence: u16,
    /// Last datagram from this peer; a timeout is a client disconnect.
    last_seen: Instant,
    /// Deltas sent but not yet acknowledged, oldest first.
    pending: VecDeque<PendingDelta>,
    /// Records waiting for the next heartbeat drain, coalesced by key.
    outbox: BTreeMap<[u8; 4], [u8; 4]>,
    /// The last accepted set sequence.  A repeated sequence is a retransmit.
    last_set_sequence: Option<u16>,
    /// The session received its close frame and is dropped.
    closed: bool,
}

impl Session {
    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    fn queue_delta(&mut self, sequence: u16, body: Vec<u8>) {
        self.pending.push_back(PendingDelta {
            sequence,
            body,
            sent_at: Instant::now(),
            retries: 0,
        });
        while self.pending.len() > DELTA_QUEUE_MAX {
            self.pending.pop_front();
        }
    }

    fn acknowledge(&mut self, sequence: u16) {
        self.pending.retain(|pending| pending.sequence != sequence);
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
///
/// The server must never send a frame to its own bound address: it would
/// receive that frame on the next loop iteration, open a session against
/// itself, and spend the receive budget parsing its own deltas.  That happens
/// when the host port and the server's UDP port are the same and the client
/// sends from a different port, which is exactly the normal Remote client.
fn send_reply_both(
    socket: &UdpSocket,
    frame: &[u8],
    target: SocketAddr,
    peer: SocketAddr,
) -> io::Result<usize> {
    let local = socket.local_addr().ok();
    let mut sent = 0;
    if Some(target) != local {
        sent = send_reply(socket, frame, target)?;
    }
    if target != peer && Some(peer) != local {
        let _ = socket.send_to(frame, peer);
    }
    Ok(sent)
}

/// Retransmit the oldest unacknowledged delta of every session.
///
/// A delta that is not acknowledged after five ticks is repeated as `0x0d`
/// with the same sequence.  After fifteen retries the session is closed with
/// `0x11` and dropped.
fn retransmit_all(
    socket: &UdpSocket,
    sessions: &mut HashMap<SocketAddr, Session>,
    reply_port: Option<u16>,
) {
    let now = Instant::now();
    for (addr, session) in sessions.iter_mut() {
        let Some(pending) = session.pending.front_mut() else {
            continue;
        };
        if now.duration_since(pending.sent_at) < DELTA_RETRY_AFTER {
            continue;
        }
        if pending.retries >= DELTA_RETRY_MAX {
            session.closed = true;
            continue;
        }
        pending.retries += 1;
        pending.sent_at = now;
        let target = reply_target(*addr, reply_port);
        let frame = frame(
            CMD_DELTA_RETRY,
            session.magic,
            pending.sequence,
            &pending.body,
        );
        let _ = send_reply_both(socket, &frame, target, *addr);
    }
    let closed: Vec<SocketAddr> = sessions
        .iter()
        .filter(|(_, session)| session.closed)
        .map(|(addr, _)| *addr)
        .collect();
    for addr in closed {
        if let Some(session) = sessions.remove(&addr) {
            let target = reply_target(addr, reply_port);
            let close = frame(CMD_SESSION_CLOSE, session.magic, 0, &[]);
            let _ = send_reply_both(socket, &close, target, addr);
        }
    }
}

/// Send one delta and keep it for acknowledgement.
fn send_delta(
    socket: &UdpSocket,
    session: &mut Session,
    target: SocketAddr,
    peer: SocketAddr,
    command: u8,
    records: &[Record],
) {
    let sequence = session.next_sequence();
    let body = encode_records(records);
    let frame = frame(command, session.magic, sequence, &body);
    let _ = send_reply_both(socket, &frame, target, peer);
    session.queue_delta(sequence, body);
}

/// Add records to the next heartbeat drain.  A later value for the same key
/// replaces the earlier one.
fn queue_records(session: &mut Session, records: &[Record]) {
    for (key, value) in records {
        session.outbox.insert(*key, *value);
    }
}

/// Drain one coalesced delta when no earlier delta is in flight.
fn flush_outbox(
    socket: &UdpSocket,
    session: &mut Session,
    target: SocketAddr,
    peer: SocketAddr,
) {
    if !session.pending.is_empty() || session.outbox.is_empty() {
        return;
    }
    let records: Vec<Record> = std::mem::take(&mut session.outbox).into_iter().collect();
    send_delta(socket, session, target, peer, CMD_DELTA, &records);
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
                    || error.kind() == io::ErrorKind::TimedOut
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                let now = Instant::now();
                let expired: Vec<SocketAddr> = sessions
                    .iter()
                    .filter(|(_, session)| {
                        now.duration_since(session.last_seen) >= Duration::from_secs(5)
                    })
                    .map(|(addr, _)| *addr)
                    .collect();
                if !expired.is_empty() {
                    save_now.store(true, Ordering::Relaxed);
                }
                for addr in expired {
                    if let Some(session) = sessions.remove(&addr) {
                        let target = reply_target(addr, reply_port);
                        let close = frame(CMD_SESSION_CLOSE, session.magic, 0, &[]);
                        let _ = send_reply_both(&socket, &close, target, addr);
                    }
                }
                retransmit_all(&socket, &mut sessions, reply_port);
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
        let session = sessions.entry(peer).or_insert_with(|| Session {
            magic: parsed.magic,
            sequence: 0,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            outbox: BTreeMap::new(),
            last_set_sequence: None,
            closed: false,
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
                // A repeated sequence is the client's retransmit.  The host
                // acknowledges it and does not apply the records again.
                let repeated = session.last_set_sequence == Some(parsed.sequence);
                session.last_set_sequence = Some(parsed.sequence);
                if writes.is_empty() || repeated {
                    continue;
                }
                // The registration record is not a device parameter.  It is
                // echoed in the delta so the client confirms the session; a
                // session without the echo ends after a few seconds.
                let delta = match backend.lock() {
                    Ok(mut backend) => apply_set(&mut **backend, &writes),
                    Err(_) => continue,
                };
                debug!("set {} record(s), {} queued", writes.len(), delta.len());
                queue_records(session, &delta);
            }
            CMD_SET_RETRY => {
                // The client repeats a set it has not seen acknowledged.
                // The records were applied on the first frame, so only the
                // acknowledgement and the pending delta are repeated.
                let ack = frame(CMD_ACK, session.magic, parsed.sequence, &[]);
                let _ = send_reply_both(&socket, &ack, target, peer);
                if let Some(pending) = session.pending.front() {
                    let retry = frame(
                        CMD_DELTA_RETRY,
                        session.magic,
                        pending.sequence,
                        &pending.body,
                    );
                    let _ = send_reply_both(&socket, &retry, target, peer);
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
                            queue_records(session, &changed);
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
                flush_outbox(&socket, session, target, peer);
            }
            CMD_DELTA_ACK => {
                session.acknowledge(parsed.sequence);
                debug!("delta ack {} from {peer}", parsed.sequence);
            }
            other => debug!("ignored command {other:#04x} from {peer}"),
        }
        let closed = session.closed;
        if closed {
            sessions.remove(&peer);
            save_now.store(true, Ordering::Relaxed);
        }
        retransmit_all(&socket, &mut sessions, reply_port);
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
    fn an_outbox_sends_one_delta_and_coalesces_while_pending() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("timeout");
        let target = client.local_addr().expect("client address");
        let mut session = Session {
            magic: [0x5a, 1, 2],
            sequence: 0,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            outbox: BTreeMap::new(),
            last_set_sequence: None,
            closed: false,
        };
        let key = channel_key(0, 0, 0x0002, 0);
        let mut buf = [0u8; 256];

        queue_records(&mut session, &[(key, f32_value(1.0))]);
        flush_outbox(&server, &mut session, target, target);
        let (len, _) = client.recv_from(&mut buf).expect("first delta");
        assert_eq!(session.pending.len(), 1);
        assert!(len >= HEADER_LEN);

        queue_records(&mut session, &[(key, f32_value(0.0))]);
        flush_outbox(&server, &mut session, target, target);
        assert!(client.recv_from(&mut buf).is_err(), "one delta in flight");

        let sequence = session.pending.front().expect("pending").sequence;
        session.acknowledge(sequence);
        flush_outbox(&server, &mut session, target, target);
        let (len, _) = client.recv_from(&mut buf).expect("second delta");
        let records = decode_records(&buf[HEADER_LEN..len]);
        assert_eq!(records, vec![(key, f32_value(0.0))]);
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

    #[test]
    fn an_acknowledgement_clears_only_its_delta() {
        let mut session = Session {
            magic: [0x5a, 1, 2],
            sequence: 0,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            outbox: BTreeMap::new(),
            last_set_sequence: None,
            closed: false,
        };
        session.queue_delta(1, vec![0]);
        session.queue_delta(2, vec![0]);
        session.acknowledge(1);
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].sequence, 2);
    }

    #[test]
    fn a_delta_retry_uses_the_same_sequence() {
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let peer = receiver.local_addr().unwrap();
        let mut session = Session {
            magic: [0x5a, 1, 2],
            sequence: 0,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            outbox: BTreeMap::new(),
            last_set_sequence: None,
            closed: false,
        };
        session.queue_delta(7, vec![0]);
        session.pending.front_mut().unwrap().sent_at = Instant::now() - Duration::from_millis(200);
        let mut sessions = HashMap::new();
        sessions.insert(peer, session);
        retransmit_all(&sender, &mut sessions, Some(peer.port()));
        let mut buf = [0u8; 64];
        let (len, _) = receiver.recv_from(&mut buf).unwrap();
        let parsed = header(&buf[..len]).unwrap();
        assert_eq!(parsed.command, CMD_DELTA_RETRY);
        assert_eq!(parsed.sequence, 7);
    }

    #[test]
    fn an_unacknowledged_delta_closes_the_session() {
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let peer = receiver.local_addr().unwrap();
        let mut session = Session {
            magic: [0x5a, 1, 2],
            sequence: 0,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            outbox: BTreeMap::new(),
            last_set_sequence: None,
            closed: false,
        };
        session.queue_delta(9, vec![0]);
        {
            let pending = session.pending.front_mut().unwrap();
            pending.retries = DELTA_RETRY_MAX;
            pending.sent_at = Instant::now() - Duration::from_millis(200);
        }
        let mut sessions = HashMap::new();
        sessions.insert(peer, session);
        retransmit_all(&sender, &mut sessions, Some(peer.port()));
        let mut buf = [0u8; 64];
        let (len, _) = receiver.recv_from(&mut buf).unwrap();
        assert_eq!(header(&buf[..len]).unwrap().command, CMD_SESSION_CLOSE);
        assert!(sessions.is_empty());
    }

    #[test]
    fn the_receive_buffer_covers_a_large_set_frame() {
        assert!(MAX_DATAGRAM >= HEADER_LEN + 2000 * 8);
    }

    #[test]
    fn a_reply_is_not_sent_to_the_server_own_address() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let local = server.local_addr().unwrap();
        let peer = client.local_addr().unwrap();

        send_reply_both(&server, b"reply", local, peer).unwrap();

        let mut buf = [0u8; 16];
        let (len, _) = client.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..len], b"reply");
        server
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(server.recv_from(&mut buf).is_err(), "the server read its own reply");
    }
}
