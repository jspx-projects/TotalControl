//! The UDP channel: one session per client, fixed-size frames.
//!
//! The client picks the three magic bytes and the server echoes them.  A set
//! frame is acknowledged, then the records that changed are sent back as a
//! delta.  A heartbeat is answered with one meter frame.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use log::{debug, info, warn};

use crate::backend::Backend;
use crate::meter;
use crate::record::{
    decode_records, encode_records, Key, Record, SEQUENCE_KEY, SESSION_ID_KEY,
};
use crate::remote_session::{ApplyBarrier, ChangesError, ClientKey, RemoteSessions};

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
///
/// A retransmitted delta is a `0x0b` frame with the pending sequence.  The
/// host's `0x0d` value is an internal status, not a wire command.
pub const CMD_DELTA_RETRY: u8 = CMD_DELTA;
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

/// Whether a four-byte key has odd whole-key parity.
///
/// The TotalMix FX set apply folds the key and skips every record whose
/// parity is even, before any branch dispatch. The client serializer folds
/// the parity over the whole key, so a correct client never emits an even
/// key.
fn key_has_odd_parity(key: &[u8; 4]) -> bool {
    key.iter().map(|b| b.count_ones()).sum::<u32>() % 2 == 1
}

/// Apply one set frame and return the records to echo in the delta.
///
/// The registration record is not a device parameter; it is always echoed so
/// the client confirms the session, alongside the parameters that changed.
pub(crate) fn apply_set(backend: &mut dyn Backend, writes: &[Record]) -> Vec<Record> {
    set_response(backend, writes, false)
}

/// The records a set frame is answered with.
///
/// The registration record is echoed whether or not the frame is a retransmit:
/// only a `0x0b` delta clears the client session watchdog, so a registration
/// whose echo is suppressed leaves the client re-registering.  Parameter
/// records are applied only on the first frame of a sequence, so a retransmit
/// neither writes the device again nor echoes a second copy.
fn set_response(
    backend: &mut dyn Backend,
    writes: &[Record],
    repeated: bool,
) -> Vec<Record> {
    let mut delta: Vec<Record> = writes
        .iter()
        .filter(|(key, _)| is_session_record(key))
        .copied()
        .collect();
    if repeated {
        return delta;
    }
    let model: Vec<Record> = writes
        .iter()
        .filter(|(key, _)| !is_session_record(key) && key_has_odd_parity(key))
        .copied()
        .collect();
    if !model.is_empty() {
        backend.journal_begin_windowed();
        delta.extend(backend.apply_client(&model));
    }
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

/// Heartbeats a delta waits before each retransmit, as on the host.
const DELTA_WAIT_MAX: u16 = 5;
/// How many times a delta is retransmitted before the session is freed.
const DELTA_RETRY_MAX: u16 = 15;
/// How many unacknowledged deltas one session keeps.
const DELTA_QUEUE_MAX: usize = 32;
/// The largest delta body.  The host closes the session above this size.
const DELTA_BODY_MAX: usize = 0xff00;
/// How long a session may go without a datagram before it is dropped.
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(2);

/// One delta waiting for its `0x0e` acknowledgement.
struct PendingDelta {
    sequence: u16,
    body: Vec<u8>,
    /// Retransmits already sent.
    retries: u16,
    /// Heartbeats counted since the last send.
    waits: u16,
}

/// The session key a frame names: its client IPv4 address and nonce.
///
/// Byte 0 of the frame magic is the fixed `5a`; bytes 1..3 are the 16-bit
/// state-session id.  A frame with any other fixed byte is not a Remote
/// frame.
fn client_key(peer: SocketAddr, magic: [u8; 3]) -> Option<ClientKey> {
    if magic[0] != 0x5a {
        return None;
    }
    Some(ClientKey {
        ip: peer.ip(),
        nonce: u16::from_le_bytes([magic[1], magic[2]]),
    })
}

/// Per-client session state.
struct Session {
    magic: [u8; 3],
    /// The last source address of this client.  The UDP entry key is the
    /// client IPv4 address and nonce; the source port supplies the reply
    /// address when no host port is configured.
    peer: SocketAddr,
    /// The server's connected socket for this client.  Every reply leaves on
    /// this socket, as the host's Remote server does.  The client reads its
    /// bound host port, not a duplicate on its source port.
    socket: UdpSocket,
    /// The server's own delta counter.
    sequence: u16,
    /// Last datagram from this peer; a timeout is a client disconnect.
    last_seen: Instant,
    /// Deltas sent but not yet acknowledged, oldest first.
    pending: VecDeque<PendingDelta>,
    /// The registration record waits here until the next heartbeat drain.
    /// It is echoed only to the origin session and never enters the shared
    /// change log.
    registration: Vec<Record>,
    /// The last accepted set sequence.  A repeated sequence is a retransmit.
    last_set_sequence: Option<u16>,
    /// The session received its close frame and is dropped.
    closed: bool,
    /// Drop the session without sending `0x11`.  The host frees the UDP
    /// entry silently when a delta exhausts its retransmits.
    silent_close: bool,
}

impl Session {
    /// The next delta sequence.  The host keeps twelve bits and writes the
    /// masked value in the frame header.
    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1) & 0x0fff;
        self.sequence
    }

    fn queue_delta(&mut self, sequence: u16, body: Vec<u8>) {
        self.pending.push_back(PendingDelta {
            sequence,
            body,
            retries: 0,
            waits: 0,
        });
        while self.pending.len() > DELTA_QUEUE_MAX {
            self.pending.pop_front();
        }
    }

    fn acknowledge(&mut self, sequence: u16) {
        // The client writes the delta sequence into a twelve-bit field.
        let sequence = sequence & 0x0fff;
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

/// Open the connected socket for one client session.
///
/// The host's Remote server creates one socket per client, connects it to
/// `<client IPv4>:<server port>` and sends every reply on it.  The source is
/// the server's own address and an ephemeral port, so the client's connected
/// send socket never receives a duplicate and keeps one socket to read.
fn open_session_socket(
    server: &UdpSocket,
    target: SocketAddr,
) -> io::Result<UdpSocket> {
    let local = server
        .local_addr()
        .map(|address| address.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let socket = UdpSocket::bind(SocketAddr::new(local, 0))?;
    socket.connect(target)?;
    Ok(socket)
}

impl Session {
    fn send(&self, frame: &[u8]) -> io::Result<usize> {
        self.socket.send(frame)
    }
}

/// Count one heartbeat against the oldest unacknowledged delta.
///
/// The host counts heartbeats, not wall-clock time: the first five
/// heartbeats pass, the sixth retransmits the pending delta as `0x0b`
/// with the same sequence.  After fifteen retransmits the next counted
/// heartbeat frees the session silently: no frame is sent.
fn tick_pending_delta(session: &mut Session) {
    let Some(pending) = session.pending.front_mut() else {
        return;
    };
    if pending.waits < DELTA_WAIT_MAX {
        pending.waits += 1;
        return;
    }
    if pending.retries >= DELTA_RETRY_MAX {
        session.closed = true;
        session.silent_close = true;
        return;
    }
    pending.retries += 1;
    pending.waits = 0;
    let frame = frame(
        CMD_DELTA_RETRY,
        session.magic,
        pending.sequence,
        &pending.body,
    );
    let _ = session.send(&frame);
}

/// Send one delta and keep it for acknowledgement.
fn send_delta(session: &mut Session, body: Vec<u8>) {
    let sequence = session.next_sequence();
    let frame = frame(CMD_DELTA, session.magic, sequence, &body);
    let _ = session.send(&frame);
    session.queue_delta(sequence, body);
}

/// Drain one delta when no earlier delta is in flight.
///
/// The registration echo comes from the session itself; parameter changes
/// come from the shared change log with this session's cursor.  A session
/// that fell behind the 4096-entry ring is resynced with the complete model
/// as one `0b` delta when it fits in one frame.  When the complete state does
/// not fit, the session is closed so the client refetches the full state.
fn flush_outbox(
    session: &mut Session,
    key: ClientKey,
    remote: &Arc<Mutex<RemoteSessions>>,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
) {
    if !session.pending.is_empty() {
        return;
    }
    let mut records = std::mem::take(&mut session.registration);
    let mut resync = false;
    let changes = match remote.lock() {
        Ok(mut remote) => remote.take_changes(key),
        Err(_) => return,
    };
    match changes {
        Ok(changes) => records.extend(changes),
        Err(ChangesError::Gone) => {
            session.closed = true;
            return;
        }
        Err(ChangesError::Lost) => {
            // The client cannot be brought up to date from the ring.  Send
            // the complete model as one delta and continue from the end of
            // the log.  The sequence and session-id records belong to the
            // fetch, not the model.
            let mut full = match backend.lock() {
                Ok(backend) => decode_records(&backend.blob()),
                Err(_) => {
                    warn!("backend lock is poisoned; cannot resync {key:?}");
                    session.closed = true;
                    return;
                }
            };
            full.retain(|(record_key, _)| {
                *record_key != SEQUENCE_KEY && *record_key != SESSION_ID_KEY
            });
            let moved = match remote.lock() {
                Ok(mut remote) => remote.skip_to_end(key),
                Err(_) => false,
            };
            if !moved {
                session.closed = true;
                return;
            }
            warn!(
                "session {key:?} fell behind the change log; resyncing {} record(s)",
                full.len()
            );
            records.extend(full);
            resync = true;
        }
    }
    if records.is_empty() {
        return;
    }
    let body = encode_records(&records);
    if body.len() >= DELTA_BODY_MAX {
        // The host closes a session whose delta outgrows one frame.  The
        // client refetches the full state and registers again.
        warn!(
            "{} body {} bytes exceeds the limit; closing the session",
            if resync { "resync" } else { "delta" },
            body.len()
        );
        session.closed = true;
        return;
    }
    send_delta(session, body);
}

/// One set waiting for the serialized apply worker.
struct ApplyRequest {
    key: ClientKey,
    /// The device epoch this set belongs to.  A set queued before a device
    /// switch is dropped instead of being applied to the new unit.
    epoch: u64,
    sequence: u16,
    writes: Vec<Record>,
}

/// One set the worker applied, returned to the receive loop for its delta.
struct ApplyOutcome {
    key: ClientKey,
    epoch: u64,
    sequence: u16,
    delta: Vec<Record>,
    /// The parameter keys the set itself wrote.  Every other record in
    /// `delta` was derived by the transition and must reach the origin.
    direct: Vec<Key>,
}

/// Apply one set and return the records the client sees as a result.
///
/// The backend write can take seconds on a large set, so the caller either
/// runs this on the apply worker or, when the worker is unavailable, inline
/// as the documented fallback.  `epoch` is the device epoch the set belongs
/// to; a set that reaches the lock after a switch returns `None` instead of
/// writing the new unit.
fn apply_job(
    backend: &Mutex<Box<dyn Backend>>,
    writes: &[Record],
    epoch: Option<(&AtomicU64, u64)>,
) -> Option<Vec<Record>> {
    let mut backend = match backend.lock() {
        Ok(backend) => backend,
        Err(_) => {
            warn!("backend lock is poisoned; the set cannot be applied");
            return Some(
                writes
                    .iter()
                    .filter(|(key, _)| is_session_record(key))
                    .copied()
                    .collect(),
            );
        }
    };
    if let Some((epoch, job_epoch)) = epoch {
        if epoch.load(Ordering::SeqCst) != job_epoch {
            // The lock was acquired after a device switch.  The set belongs
            // to the closed session and must not reach the new unit.
            return None;
        }
    }
    Some(set_response(&mut **backend, writes, false))
}

/// Apply sets in the order the receive loop accepted them.
///
/// One worker owns the whole apply sequence.  The receive loop never waits
/// for it, so later frames are read and acknowledged while a large set is
/// still being written to the device.
/// Whether a later set from the same client covers every record key of
/// an earlier queued set. The earlier set then cannot change the outcome:
/// the later set writes every key it wrote, with newer values.
fn superseded_by_later(batch: &[ApplyRequest], index: usize) -> bool {
    let earlier = &batch[index];
    batch[index + 1..].iter().any(|later| {
        later.key == earlier.key
            && later.epoch == earlier.epoch
            && earlier
                .writes
                .iter()
                .all(|(key, _)| later.writes.iter().any(|(later_key, _)| later_key == key))
    })
}

fn apply_worker(
    backend: Arc<Mutex<Box<dyn Backend>>>,
    jobs: Receiver<ApplyRequest>,
    results: Sender<ApplyOutcome>,
    epoch: Option<Arc<AtomicU64>>,
    state_fetch_waiting: Arc<AtomicUsize>,
    remote: Arc<Mutex<RemoteSessions>>,
) {
    while let Ok(first) = jobs.recv() {
        // Coalesce the ready backlog: a drag delivers sets faster than
        // the serialized apply (state snapshot, device write, confirm)
        // can retire them, so the queue grows and the final value lands
        // seconds late. Sets already covered by a later set from the
        // same client are finished without applying; the later set (or
        // a still later one) carries the final value for every key.
        let mut batch: Vec<ApplyRequest> = vec![first];
        while batch.len() < 256 {
            match jobs.try_recv() {
                Ok(job) => batch.push(job),
                Err(_) => break,
            }
        }
        let dropped: Vec<bool> = (0..batch.len())
            .map(|index| superseded_by_later(&batch, index))
            .collect();
        for (job, superseded) in batch.into_iter().zip(dropped) {
            if superseded {
                // Finished without applying: the barrier still completes,
                // and no delta is recorded for the covered keys.
                let outcome = ApplyOutcome {
                    key: job.key,
                    epoch: job.epoch,
                    sequence: job.sequence,
                    delta: Vec::new(),
                    direct: Vec::new(),
                };
                if results.send(outcome).is_err() {
                    return;
                }
                continue;
            }
        // A state fetch has priority over the set backlog.  Finish the set
        // already in hand, then let the fetch read the model before taking
        // the next set.  Without this the worker reacquires the model lock
        // for every queued set and a fetch waits for the whole backlog.
        while state_fetch_waiting.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(epoch) = &epoch {
            if job.epoch != epoch.load(Ordering::SeqCst) {
                // The session was closed by a device switch.  The set
                // belongs to the old unit and must not reach the new one.
                debug!(
                    "drop set {} from {:?} after a device switch",
                    job.sequence, job.key
                );
                // The set is finished without an applied record.  A state
                // fetch waiting on the apply barrier must still be released.
                let outcome = ApplyOutcome {
                    key: job.key,
                    epoch: job.epoch,
                    sequence: job.sequence,
                    delta: Vec::new(),
                    direct: Vec::new(),
                };
                if results.send(outcome).is_err() {
                    return;
                }
                continue;
            }
        }
        debug!(
            "apply set {} from {:?} ({} record(s))",
            job.sequence,
            job.key,
            job.writes.len()
        );
        let rights = remote.lock().map(|r| r.udp_rights(job.key)).unwrap_or(crate::tcs_settings::Rights::Full);
        let writes: Vec<_> = job
            .writes
            .into_iter()
            .filter(|record| crate::link::record_allowed(record, &rights))
            .collect();
        let Some(delta) = apply_job(
            &backend,
            &writes,
            epoch
                .as_ref()
                .map(|epoch| (epoch.as_ref(), job.epoch)),
        ) else {
            debug!(
                "drop set {} from {:?} after a device switch",
                job.sequence, job.key
            );
            let outcome = ApplyOutcome {
                key: job.key,
                epoch: job.epoch,
                sequence: job.sequence,
                delta: Vec::new(),
                direct: Vec::new(),
            };
            if results.send(outcome).is_err() {
                break;
            }
            continue;
        };
        let outcome = ApplyOutcome {
            key: job.key,
            epoch: job.epoch,
            sequence: job.sequence,
            delta,
            direct: writes
                .iter()
                .filter(|(key, _)| !is_session_record(key))
                .map(|(key, _)| *key)
                .collect(),
        };
        if results.send(outcome).is_err() {
            return;
        }
        }
    }
}

/// Move completed applies into the shared change log.
///
/// The channel preserves apply completion order, and one worker keeps apply
/// order equal to receive order.  A result from a previous device epoch is
/// dropped; it cannot reach a session of the new unit.
///
/// A parameter record reaches every session except the one that wrote it; the
/// origin session keeps no echo of its own write.  The registration record is
/// the exception: it is echoed to the session that sent it and to no other.
fn drain_results(
    results: &Receiver<ApplyOutcome>,
    sessions: &mut HashMap<ClientKey, Session>,
    remote: &Arc<Mutex<RemoteSessions>>,
    epoch: u64,
    barrier: &ApplyBarrier,
) {
    while let Ok(outcome) = results.try_recv() {
        if outcome.epoch == epoch && !outcome.delta.is_empty() {
            debug!(
                "set {} applied, {} record(s) distributed",
                outcome.sequence,
                outcome.delta.len()
            );
            let registration: Vec<Record> = outcome
                .delta
                .iter()
                .filter(|(key, _)| is_session_record(key))
                .copied()
                .collect();
            if !registration.is_empty() {
                if let Some(session) = sessions.get_mut(&outcome.key) {
                    session.registration.extend(registration);
                }
            }
            let parameters: Vec<Record> = outcome
                .delta
                .iter()
                .filter(|(key, _)| !is_session_record(key))
                .copied()
                .collect();
            if !parameters.is_empty() {
                if let Ok(mut remote) = remote.lock() {
                    remote.record_apply(&parameters, outcome.key.nonce, &outcome.direct);
                }
            }
        }
        // The set is finished, whether it changed a record or was dropped
        // with its device epoch.  Release a state fetch waiting on it.
        barrier.complete();
    }
}

/// Close every live session with `0x11`.
///
/// A device switch changes the served name, state and nonce generation.  The
/// client must fetch the state and register again, and `0x11` is the frame
/// that returns it to that state.  Continuing the old session would keep a
/// meter stream alive against a device the client did not register for.
fn close_sessions(sessions: &mut HashMap<ClientKey, Session>) {
    let count = sessions.len();
    for (_, session) in sessions.drain() {
        let close = frame(CMD_SESSION_CLOSE, session.magic, 0, &[]);
        let _ = session.send(&close);
    }
    if count > 0 {
        info!("closed {count} UDP session(s) with 0x11");
    }
}

/// Close every session when the served device changes.
///
/// The settings thread advances the epoch after it replaces the backend and
/// the served name.  `last_epoch` is the epoch the receive loop has already
/// handled.
fn apply_device_switch(
    epoch: &Option<Arc<AtomicU64>>,
    last_epoch: &mut u64,
    sessions: &mut HashMap<ClientKey, Session>,
    remote: &Arc<Mutex<RemoteSessions>>,
) -> bool {
    let Some(epoch) = epoch else {
        return false;
    };
    let current = epoch.load(Ordering::SeqCst);
    if current == *last_epoch {
        return false;
    }
    *last_epoch = current;
    // Clear the session table before the close frames reach the clients.  A
    // client that re-registers on its close frame must keep the entry it
    // creates for the new device.
    if let Ok(mut remote) = remote.lock() {
        remote.reset_for(current);
    }
    close_sessions(sessions);
    true
}

/// Serve the UDP channel until the process ends.
pub fn serve(
    socket: UdpSocket,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    meter_path: Option<PathBuf>,
    reply_port: Option<u16>,
    save_now: Arc<AtomicBool>,
    session_epoch: Arc<AtomicU64>,
    state_fetch_waiting: Arc<AtomicUsize>,
    barrier: Arc<ApplyBarrier>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
) -> io::Result<()> {
    serve_with_stop(
        socket,
        backend,
        remote,
        meter_path,
        reply_port,
        save_now,
        Some(stop),
        Some(session_epoch),
        state_fetch_waiting,
        barrier,
        Some(done),
    )
}

/// Serve the UDP channel, with an optional stop flag for tests.
fn serve_with_stop(
    socket: UdpSocket,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    remote: Arc<Mutex<RemoteSessions>>,
    meter_path: Option<PathBuf>,
    reply_port: Option<u16>,
    save_now: Arc<AtomicBool>,
    stop: Option<Arc<AtomicBool>>,
    session_epoch: Option<Arc<AtomicU64>>,
    state_fetch_waiting: Arc<AtomicUsize>,
    barrier: Arc<ApplyBarrier>,
    done: Option<Arc<AtomicBool>>,
) -> io::Result<()> {
    let (job_tx, job_rx) = mpsc::channel::<ApplyRequest>();
    let (result_tx, result_rx) = mpsc::channel::<ApplyOutcome>();
    let worker_backend = Arc::clone(&backend);
    let worker_epoch = session_epoch.as_ref().map(Arc::clone);
    let worker_fetch_gate = Arc::clone(&state_fetch_waiting);
    let worker_remote = Arc::clone(&remote);
    if let Err(error) = std::thread::Builder::new()
        .name("remote-apply".into())
        .spawn(move || {
            apply_worker(
                worker_backend,
                job_rx,
                result_tx,
                worker_epoch,
                worker_fetch_gate,
                worker_remote,
            )
        })
    {
        // The receive loop falls back to applying a set inline because the
        // job channel has no receiver.
        warn!("cannot start the Remote apply worker: {error}");
    }
    let mut sessions: HashMap<ClientKey, Session> = HashMap::new();
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let mut last_poll = Instant::now();
    let mut last_expiry_sweep = Instant::now();
    // The last stale-nonce session close sent per client key.  One close per
    // second is enough: the decoded client refetches the state on the first.
    let mut stale_close_sent: HashMap<ClientKey, Instant> = HashMap::new();
    let mut last_epoch = session_epoch
        .as_ref()
        .map_or(0, |epoch| epoch.load(Ordering::SeqCst));
    // A switch handled just before the receive drops the datagram that was
    // in flight, so it cannot be applied to the new device.
    let mut drop_datagram = false;
    // The last real meter body read from the backend.  A heartbeat uses it
    // while the apply worker holds the backend lock, so meters never stall
    // the receive loop.  It starts from a real reading, never a synthetic
    // one: a client must not receive a frame the device did not produce.
    let mut meter_body: Option<Vec<u8>> = match backend.lock() {
        Ok(mut backend) => Some(meter::encode(&backend.meters())),
        Err(_) => None,
    };
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    loop {
        if stop
            .as_ref()
            .map_or(false, |flag| flag.load(Ordering::Relaxed))
        {
            // A server that stops must return every client to the fetch
            // state; a live client would otherwise keep the old session and
            // its stale Control Room.
            close_sessions(&mut sessions);
            if let Some(done) = &done {
                done.store(true, Ordering::SeqCst);
            }
            return Ok(());
        }
        if apply_device_switch(
            &session_epoch,
            &mut last_epoch,
            &mut sessions,
            &remote,
        ) {
            save_now.store(true, Ordering::Relaxed);
            drop_datagram = true;
        }
        drain_results(&result_rx, &mut sessions, &remote, last_epoch, &barrier);
        // Expire idle sessions on a timer, not only on a receive timeout.
        // A live client's heartbeat stream keeps resetting the 500 ms read
        // timeout, so a timeout-only sweep never runs while any client
        // talks and dead sessions leak their sockets without bound.
        if last_expiry_sweep.elapsed() >= Duration::from_millis(100) {
            last_expiry_sweep = Instant::now();
            let now = Instant::now();
            let expired: Vec<ClientKey> = sessions
                .iter()
                .filter(|(key, session)| {
                    now.duration_since(session.last_seen) >= SESSION_IDLE_TIMEOUT
                        || !remote.lock().map(|remote| remote.contains(**key)).unwrap_or(false)
                })
                .map(|(key, _)| *key)
                .collect();
            if !expired.is_empty() {
                save_now.store(true, Ordering::Relaxed);
            }
            for key in expired {
                if let Some(session) = sessions.remove(&key) {
                    if let Ok(mut remote) = remote.lock() {
                        remote.remove_udp(key);
                    }
                    let close = frame(CMD_SESSION_CLOSE, session.magic, 0, &[]);
                    let _ = session.send(&close);
                }
            }
            stale_close_sent
                .retain(|_, sent| now.duration_since(*sent) < Duration::from_secs(1));
        }
        let (read, peer) = match socket.recv_from(&mut buf) {
            Ok(value) => value,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                drain_results(&result_rx, &mut sessions, &remote, last_epoch, &barrier);
                continue;
            }
            Err(error) => return Err(error),
        };
        drain_results(&result_rx, &mut sessions, &remote, last_epoch, &barrier);
        if drop_datagram {
            drop_datagram = false;
            continue;
        }
        if apply_device_switch(
            &session_epoch,
            &mut last_epoch,
            &mut sessions,
            &remote,
        ) {
            save_now.store(true, Ordering::Relaxed);
            continue;
        }
        let datagram = &buf[..read];
        let mut offset = 0usize;
        while offset < datagram.len() {
            let Some(parsed) = header(&datagram[offset..]) else {
                warn!("short datagram from {peer}: {} bytes", datagram.len() - offset);
                break;
            };
            let frame_len = parsed.length as usize;
            if frame_len < HEADER_LEN || frame_len > datagram.len() - offset {
                warn!(
                    "frame length {frame_len} does not fit {} bytes from {peer}",
                    datagram.len() - offset
                );
                break;
            }
            let data = &datagram[offset..offset + frame_len];
            offset += frame_len;
            let Some(key) = client_key(peer, parsed.magic) else {
                debug!("frame with a bad fixed byte from {peer} dropped");
                continue;
            };
            // A UDP frame is accepted only when its nonce and client IPv4
            // address match a session entry created by `?t=all`.  The decoded
            // host drops a frame with no live entry without a reply.  TCS
            // answers a heartbeat or a registration set with no live entry
            // with a session close instead: the decoded client returns to
            // the state-fetch state on `0x11`, takes a new nonce from the
            // next `?t=all` and registers again, so an already-running
            // client attaches to a restarted server at once instead of
            // waiting for its watchdog.  Every other frame with no live
            // entry is dropped without a reply, as on the host.
            if !remote
                .lock()
                .map(|remote| remote.contains(key))
                .unwrap_or(false)
            {
                let attaches = parsed.command == CMD_HEARTBEAT
                    || (parsed.command == CMD_SET
                        && (data.len() - HEADER_LEN) % 8 == 0
                        && decode_records(&data[HEADER_LEN..])
                            .iter()
                            .any(|(record_key, _)| is_session_record(record_key)));
                if attaches {
                    let now = Instant::now();
                    let due = stale_close_sent
                        .get(&key)
                        .map_or(true, |sent| {
                            now.duration_since(*sent) >= Duration::from_secs(1)
                        });
                    if due {
                        stale_close_sent.insert(key, now);
                        let close = frame(CMD_SESSION_CLOSE, parsed.magic, 0, &[]);
                        let target = reply_target(peer, reply_port);
                        let _ = socket.send_to(&close, target);
                        debug!(
                            "frame from {peer} has no live session for {key:?}; \
                             session close sent to {target}"
                        );
                    }
                } else {
                    debug!("frame from {peer} has no live session for {key:?}; dropped");
                }
                continue;
            }
            // Device-originated changes (front panel, another controller) are one
            // shared change.  Poll once and append the records to the shared log;
            // the client's own writes are absorbed into the poll baseline by the
            // backend, so they are not echoed here.
            if parsed.command == CMD_HEARTBEAT
                && last_poll.elapsed() >= Duration::from_millis(100)
                && !sessions.is_empty()
            {
                let mut changed = Vec::new();
                match backend.try_lock() {
                    Ok(mut backend) => {
                        last_poll = Instant::now();
                        changed = backend.poll_changes();
                    }
                    Err(TryLockError::WouldBlock) => {}
                    Err(TryLockError::Poisoned(_)) => {
                        last_poll = Instant::now();
                    }
                }
                if !changed.is_empty() {
                    if let Ok(mut remote) = remote.lock() {
                        remote.record(&changed, None);
                    }
                }
            }
            let session = match sessions.entry(key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let target = reply_target(peer, reply_port);
                    let client = match open_session_socket(&socket, target) {
                        Ok(socket) => socket,
                        Err(error) => {
                            warn!("cannot open session socket for {peer}: {error}");
                            continue;
                        }
                    };
                    entry.insert(Session {
                        magic: parsed.magic,
                        peer,
                        socket: client,
                        sequence: 0,
                        last_seen: Instant::now(),
                        pending: VecDeque::new(),
                        registration: Vec::new(),
                        last_set_sequence: None,
                        closed: false,
                        silent_close: false,
                    })
                }
            };
            session.magic = parsed.magic;
            if session.peer != peer {
                // The source port is not part of the session key.  A client
                // that rebinds keeps its entry; move the connected reply
                // socket to the new source address so replies still arrive.
                session.peer = peer;
                let target = reply_target(peer, reply_port);
                if let Err(error) = session.socket.connect(target) {
                    warn!("session socket reconnect to {target} failed: {error}");
                }
            }
            session.last_seen = Instant::now();
            if let Ok(mut remote) = remote.lock() {
                remote.note_frame(key);
            }
            let target = reply_target(peer, reply_port);

            match parsed.command {
                CMD_SET => {
                    // The client registers the session with one record and needs
                    // to see it echoed; the model keeps it so a later state fetch
                    // confirms the registration.  The set sequence is twelve
                    // bits on the wire; the host compares the masked value.
                    let set_sequence = parsed.sequence & 0x0fff;
                    // A body whose length is not a multiple of eight is
                    // acknowledged and its sequence stored, but not applied.
                    let writes = if (data.len() - HEADER_LEN) % 8 == 0 {
                        decode_records(&data[HEADER_LEN..])
                    } else {
                        Vec::new()
                    };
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
                    let sent = match session.send(&ack) {
                        Ok(sent) => sent,
                        Err(error) => {
                            // A closed client port reports ECONNREFUSED on the
                            // connected session socket.  The session is gone;
                            // the receive loop keeps serving the other clients.
                            warn!("ack to {target} failed: {error}");
                            session.closed = true;
                            0
                        }
                    };
                    debug!("ack {sent} bytes -> {target}");
                    // A repeated sequence is the client's retransmit.  The host
                    // acknowledges it and does not apply the parameter records
                    // again.  A repeated frame that carries the registration is
                    // still echoed: only a 0x0b delta clears the client session
                    // watchdog.
                    let repeated = session.last_set_sequence == Some(set_sequence);
                    session.last_set_sequence = Some(set_sequence);
                    let registration_only = writes.iter().all(|(key, _)| is_session_record(key));
                    if repeated || registration_only {
                        // No backend write is needed: a repeated frame applies
                        // nothing, and a registration is only echoed.
                        let delta: Vec<Record> = writes
                            .iter()
                            .filter(|(key, _)| is_session_record(key))
                            .copied()
                            .collect();
                        if delta.is_empty() {
                            continue;
                        }
                        debug!(
                            "set {} record(s), {} echoed (seq {}, repeated {})",
                            writes.len(),
                            delta.len(),
                            set_sequence,
                            repeated
                        );
                        session.registration.extend(delta);
                    } else {
                        let request = ApplyRequest {
                            key,
                            epoch: last_epoch,
                            sequence: set_sequence,
                            writes,
                        };
                        barrier.accept();
                        if let Err(mpsc::SendError(request)) = job_tx.send(request) {
                            // The worker is gone.  Apply on the receive loop
                            // rather than drop an accepted set; the protocol
                            // keeps acking and ordering, at the cost of the
                            // responsiveness the worker provides.
                            warn!("apply worker unavailable; applying set inline");
                            if let Some(delta) = apply_job(&backend, &request.writes, None) {
                                let registration: Vec<Record> = delta
                                    .iter()
                                    .filter(|(key, _)| is_session_record(key))
                                    .copied()
                                    .collect();
                                if !registration.is_empty() {
                                    session.registration.extend(registration);
                                }
                                let parameters: Vec<Record> = delta
                                    .iter()
                                    .filter(|(key, _)| !is_session_record(key))
                                    .copied()
                                    .collect();
                                if !parameters.is_empty() {
                                    let direct: Vec<Key> = request
                                        .writes
                                        .iter()
                                        .filter(|(key, _)| !is_session_record(key))
                                        .map(|(key, _)| *key)
                                        .collect();
                                    if let Ok(mut remote) = remote.lock() {
                                        remote.record_apply(&parameters, key.nonce, &direct);
                                    }
                                }
                            }
                            // The inline apply has reached the change log.
                            barrier.complete();
                        }
                    }
                }
                CMD_SET_RETRY => {
                    // The client repeats a set it has not seen acknowledged.
                    // The records were applied on the first frame, so only the
                    // acknowledgement and the pending delta are repeated.
                    let ack = frame(CMD_ACK, session.magic, parsed.sequence, &[]);
                    let _ = session.send(&ack);
                    if let Some(pending) = session.pending.front() {
                        let retry = frame(
                            CMD_DELTA_RETRY,
                            session.magic,
                            pending.sequence,
                            &pending.body,
                        );
                        let _ = session.send(&retry);
                    }
                }
                CMD_HEARTBEAT => {
                    // The device poll ran before the session lookup and queued
                    // any device-originated changes to every session.  A
                    // heartbeat must still be answered while the apply worker
                    // holds the backend lock, so the meter read never waits for
                    // that lock.
                    let frame = match meter_path
                        .as_ref()
                        .and_then(|path| std::fs::read(path).ok())
                        .filter(|data| data.len() == meter::FRAME_LEN)
                    {
                        Some(mut copy) => {
                            copy[1..4].copy_from_slice(&session.magic);
                            Some(copy)
                        }
                        None => match backend.try_lock() {
                            Ok(mut backend) => {
                                let words = backend.meters();
                                let body = meter::encode(&words);
                                meter_body = Some(body.clone());
                                Some(frame(CMD_METERS, session.magic, 0, &body))
                            }
                            // A synthetic or zero frame is not a device reading.
                            // Reuse the last real body, or send no meter frame
                            // until one exists; the client still gets the ack and
                            // the delta.
                            Err(TryLockError::WouldBlock) | Err(TryLockError::Poisoned(_)) => {
                                meter_body
                                    .as_ref()
                                    .map(|body| frame(CMD_METERS, session.magic, 0, body))
                            }
                        },
                    };
                    if let Ok(mut remote) = remote.lock() {
                        remote.note_heartbeat(key);
                    }
                    match frame {
                        Some(frame) => match session.send(&frame) {
                            Ok(sent) => debug!("meters {sent} bytes -> {target}"),
                            Err(error) => {
                                // A closed client port reports ECONNREFUSED on
                                // the connected session socket.  Drop the
                                // session and keep the receive loop alive.
                                warn!("meters to {target} failed: {error}");
                                session.closed = true;
                            }
                        },
                        None => debug!("meters skipped: no real reading yet"),
                    }
                    // A delta that was already in flight before this heartbeat
                    // counts the heartbeat; a delta sent by this heartbeat
                    // starts counting at the next one.
                    let in_flight = session.pending.front().map(|pending| pending.sequence);
                    flush_outbox(session, key, &remote, &backend);
                    if in_flight.is_some()
                        && session
                            .pending
                            .front()
                            .is_some_and(|pending| Some(pending.sequence) == in_flight)
                    {
                        tick_pending_delta(session);
                    }
                }
                CMD_DELTA_ACK => {
                    session.acknowledge(parsed.sequence);
                    debug!("delta ack {} from {peer}", parsed.sequence);
                }
                other => debug!("ignored command {other:#04x} from {peer}"),
            }
            let closed = session.closed;
            if closed {
                if let Some(session) = sessions.remove(&key) {
                    if let Ok(mut remote) = remote.lock() {
                        remote.remove_udp(key);
                    }
                    if !session.silent_close {
                        let close = frame(CMD_SESSION_CLOSE, session.magic, 0, &[]);
                        let _ = session.send(&close);
                    }
                }
                save_now.store(true, Ordering::Relaxed);
            }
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
    fn an_even_parity_record_is_dropped_before_apply() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let mut backend = crate::backend::BlobBackend::empty();
        let mute = channel_key(0, 0, 0x0002, 0);
        // Flip the parity bit: the masked kind is unchanged, the whole-key
        // parity is now even, and the host apply skips the record.
        let mut even = mute;
        even[3] ^= 0x80;
        assert!(!key_has_odd_parity(&even));
        assert!(key_has_odd_parity(&mute));
        let writes = vec![(even, f32_value(1.0))];
        let delta = apply_set(&mut backend, &writes);
        assert!(delta.is_empty());
        assert!(decode_records(&backend.blob()).iter().all(|(k, _)| *k != even));
    }

    /// A monitor assignment writes a derived link the client never sent.
    /// The writer must receive it, or its Control Room keeps the base
    /// channel only and leaves the odd channel behind.
    #[test]
    fn a_derived_relink_reaches_the_client_that_assigned_main() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;
        use totalcontrol_core::mock::MockDevice;
        use totalcontrol_core::RmeDevice as _;

        let mut core =
            crate::core_backend::CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        // AN 5/6 is internal output array pair 3 and display base channel 4.
        core.device_mut()
            .set_output_linked(3, false)
            .expect("split AN 5/6");
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(core)));

        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(3000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic = [0x5a, 0x31, 0x42];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        let link = channel_key(2, 4, 0, 0);
        let main = [0x11, 0, 0, 0xb0];
        let body = encode_records(&[(main, f32_value(4.0))]);
        client
            .send_to(&frame(CMD_SET, magic, 5, &body), server_addr)
            .expect("set");
        recv_command(&client, CMD_ACK);
        std::thread::sleep(Duration::from_millis(100));
        // A heartbeat wakes the receive loop so it drains the apply result.
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&client, CMD_METERS);
        let (_, records) = recv_command(&client, CMD_DELTA);
        assert!(
            records.contains(&(link, f32_value(1.0))),
            "the derived relink did not reach the writer: {records:?}"
        );
        assert!(
            !records.iter().any(|(key, _)| *key == main),
            "the writer's own record was echoed: {records:?}"
        );

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_repeated_registration_is_echoed_again() {
        use crate::record::f32_value;

        let mut backend = crate::backend::BlobBackend::empty();
        let writes = vec![(SESSION_KEY, f32_value(0.0))];
        let first = set_response(&mut backend, &writes, false);
        assert_eq!(first, writes);
        let repeat = set_response(&mut backend, &writes, true);
        assert_eq!(repeat, writes);
    }

    #[test]
    fn a_repeated_set_does_not_apply_the_parameter_again() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let mut backend = crate::backend::BlobBackend::empty();
        let mute = channel_key(0, 0, 0x0002, 0);
        let first = set_response(&mut backend, &[(mute, f32_value(1.0))], false);
        assert_eq!(first, vec![(mute, f32_value(1.0))]);
        let repeat = set_response(&mut backend, &[(mute, f32_value(0.0))], true);
        assert!(repeat.is_empty());
    }

    #[test]
    fn a_repeated_set_echoes_only_the_registration() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let mut backend = crate::backend::BlobBackend::empty();
        let mute = channel_key(0, 0, 0x0002, 0);
        let writes = vec![(SESSION_KEY, f32_value(0.0)), (mute, f32_value(0.0))];
        let delta = set_response(&mut backend, &writes, true);
        assert_eq!(delta, vec![(SESSION_KEY, f32_value(0.0))]);
    }

    /// A backend whose apply blocks until the test releases it.
    struct Gate {
        started: std::sync::atomic::AtomicUsize,
        release: Mutex<mpsc::Receiver<()>>,
        applied: Mutex<Vec<Vec<Record>>>,
    }

    struct GatedBackend {
        inner: crate::backend::BlobBackend,
        gate: Arc<Gate>,
    }

    impl Backend for GatedBackend {
        fn blob(&self) -> Vec<u8> {
            self.inner.blob()
        }

        fn apply(&mut self, records: &[Record]) -> Vec<Record> {
            self.gate.started.fetch_add(1, Ordering::SeqCst);
            let release = self.gate.release.lock().expect("release gate");
            release.recv().expect("apply release");
            self.gate
                .applied
                .lock()
                .expect("applied log")
                .push(records.to_vec());
            self.inner.apply(records)
        }

        fn meters(&mut self) -> [u32; meter::SLOTS] {
            [meter::word(-6.0, -3.0, false); meter::SLOTS]
        }

        fn poll_changes(&mut self) -> Vec<Record> {
            Vec::new()
        }
    }

    struct PollingBackend {
        inner: crate::backend::BlobBackend,
        changes: Arc<Mutex<Vec<Record>>>,
    }

    impl Backend for PollingBackend {
        fn blob(&self) -> Vec<u8> {
            self.inner.blob()
        }

        fn apply(&mut self, records: &[Record]) -> Vec<Record> {
            self.inner.apply(records)
        }

        fn meters(&mut self) -> [u32; meter::SLOTS] {
            [0; meter::SLOTS]
        }

        fn poll_changes(&mut self) -> Vec<Record> {
            std::mem::take(&mut *self.changes.lock().expect("poll changes"))
        }
    }

    fn test_remote() -> Arc<Mutex<RemoteSessions>> {
        Arc::new(Mutex::new(RemoteSessions::new()))
    }

    fn test_backend() -> Arc<Mutex<Box<dyn Backend>>> {
        Arc::new(Mutex::new(Box::new(crate::backend::BlobBackend::empty())))
    }

    fn register(remote: &Arc<Mutex<RemoteSessions>>, magic: [u8; 3]) -> ClientKey {
        let key = ClientKey {
            ip: "127.0.0.1".parse().unwrap(),
            nonce: u16::from_le_bytes([magic[1], magic[2]]),
        };
        remote
            .lock()
            .expect("remote sessions")
            .register_udp(key);
        key
    }

    fn blank_session(magic: [u8; 3], sequence: u16) -> Session {
        Session {
            magic,
            peer: "127.0.0.1:50000".parse().unwrap(),
            socket: UdpSocket::bind(("127.0.0.1", 0)).expect("session socket"),
            sequence,
            last_seen: Instant::now(),
            pending: VecDeque::new(),
            registration: Vec::new(),
            last_set_sequence: None,
            closed: false,
            silent_close: false,
        }
    }

    fn attach(session: &mut Session, target: SocketAddr) {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).expect("session socket");
        socket.connect(target).expect("connect session socket");
        session.socket = socket;
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        for _ in 0..400 {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for the test condition");
    }

    fn recv_command(client: &UdpSocket, command: u8) -> (Header, Vec<Record>) {
        let mut buf = vec![0u8; MAX_DATAGRAM];
        let (len, _) = client.recv_from(&mut buf).expect("frame");
        let parsed = header(&buf[..len]).expect("header");
        assert_eq!(parsed.length as usize, len);
        assert_eq!(parsed.command, command, "unexpected frame command");
        let records = if command == CMD_DELTA {
            decode_records(&buf[HEADER_LEN..len])
        } else {
            Vec::new()
        };
        (parsed, records)
    }

    fn expect_no_frame(client: &UdpSocket) {
        let mut buf = [0u8; 64];
        client
            .set_read_timeout(Some(Duration::from_millis(150)))
            .expect("client timeout");
        assert!(
            client.recv_from(&mut buf).is_err(),
            "unexpected frame for this session"
        );
        client
            .set_read_timeout(Some(Duration::from_millis(1000)))
            .expect("client timeout");
    }

    #[test]
    fn a_set_is_acknowledged_while_the_previous_apply_is_running() {
        use crate::record::f32_value;

        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: std::sync::atomic::AtomicUsize::new(0),
            release: Mutex::new(release_rx),
            applied: Mutex::new(Vec::new()),
        });
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(GatedBackend {
                inner: crate::backend::BlobBackend::empty(),
                gate: Arc::clone(&gate),
            })));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let writer = UdpSocket::bind("127.0.0.1:0").expect("writer socket");
        let observer = UdpSocket::bind("127.0.0.1:0").expect("observer socket");
        for client in [&writer, &observer] {
            client
                .set_read_timeout(Some(Duration::from_millis(1000)))
                .expect("client timeout");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let writer_magic = [0x5a, 0x21, 0x43];
        let observer_magic = [0x5a, 0x22, 0x44];
        register(&remote, writer_magic);
        register(&remote, observer_magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        let magic = writer_magic;
        let first = [0x11, 0, 0, 0xb0];
        let second = [0x21, 0, 0, 0xb0];
        let third = [0x31, 0, 0, 0x30];
        let send_set = |sequence: u16, records: &[Record]| {
            let body = encode_records(records);
            writer
                .send_to(&frame(CMD_SET, magic, sequence, &body), server_addr)
                .expect("set");
        };

        // The observer has its own session and receives the writer's changes.
        observer
            .send_to(&frame(CMD_HEARTBEAT, observer_magic, 0, &[]), server_addr)
            .expect("observer heartbeat");
        recv_command(&observer, CMD_METERS);

        // The first set locks the backend.  The duplicate is a retransmit
        // and the third set is a new sequence that must be read and acked
        // while the first apply is still blocked.
        send_set(5, &[(first, f32_value(1.0)), (second, f32_value(1.0))]);
        wait_for(|| gate.started.load(Ordering::SeqCst) == 1);
        send_set(5, &[(first, f32_value(0.0))]);
        send_set(6, &[(third, f32_value(1.0))]);

        let started = Instant::now();
        let (_, _) = recv_command(&writer, CMD_ACK);
        let (_, _) = recv_command(&writer, CMD_ACK);
        let (_, _) = recv_command(&writer, CMD_ACK);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "acknowledgements waited for the first apply"
        );
        assert_eq!(
            gate.started.load(Ordering::SeqCst),
            1,
            "the repeated sequence must not start an apply"
        );

        // Release the first apply.  The observer receives the first delta;
        // the writer receives no echo of its own parameter records.
        release_tx.send(()).expect("release first apply");
        wait_for(|| gate.applied.lock().expect("applied log").len() == 1);
        wait_for(|| gate.started.load(Ordering::SeqCst) == 2);
        observer
            .send_to(
                &frame(CMD_HEARTBEAT, observer_magic, 0, &[]),
                server_addr,
            )
            .expect("observer heartbeat");
        recv_command(&observer, CMD_METERS);
        let (delta, records) = recv_command(&observer, CMD_DELTA);
        assert!(records.contains(&(first, f32_value(1.0))));
        assert!(records.contains(&(second, f32_value(1.0))));
        assert!(!records.iter().any(|(key, _)| *key == third));
        observer
            .send_to(
                &frame(CMD_DELTA_ACK, observer_magic, delta.sequence, &[]),
                server_addr,
            )
            .expect("delta ack");
        writer
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("writer heartbeat");
        recv_command(&writer, CMD_METERS);
        expect_no_frame(&writer);

        release_tx.send(()).expect("release second apply");
        wait_for(|| gate.applied.lock().expect("applied log").len() == 2);
        observer
            .send_to(
                &frame(CMD_HEARTBEAT, observer_magic, 0, &[]),
                server_addr,
            )
            .expect("observer heartbeat");
        recv_command(&observer, CMD_METERS);
        let (delta, records) = recv_command(&observer, CMD_DELTA);
        assert_eq!(records, vec![(third, f32_value(1.0))]);
        observer
            .send_to(
                &frame(CMD_DELTA_ACK, observer_magic, delta.sequence, &[]),
                server_addr,
            )
            .expect("delta ack");
        writer
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("writer heartbeat");
        recv_command(&writer, CMD_METERS);
        expect_no_frame(&writer);

        // The session is still live and no repeated parameter was applied.
        writer
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&writer, CMD_METERS);
        let applied = gate.applied.lock().expect("applied log");
        assert_eq!(applied.len(), 2);
        assert_eq!(
            applied[0],
            vec![(first, f32_value(1.0)), (second, f32_value(1.0))]
        );
        assert_eq!(applied[1], vec![(third, f32_value(1.0))]);
        drop(applied);

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_state_fetch_barrier_waits_for_the_apply_worker() {
        use crate::record::f32_value;

        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: std::sync::atomic::AtomicUsize::new(0),
            release: Mutex::new(release_rx),
            applied: Mutex::new(Vec::new()),
        });
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(GatedBackend {
                inner: crate::backend::BlobBackend::empty(),
                gate: Arc::clone(&gate),
            })));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(1000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic = [0x5a, 0x11, 0x22];
        register(&remote, magic);
        let barrier = Arc::new(ApplyBarrier::new());
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_barrier = Arc::clone(&barrier);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                server_barrier,
                None,
            )
            .expect("server");
        });

        // The receive path accepts the set and the apply worker starts it.
        let body = encode_records(&[([0x11, 0, 0, 0xb0], f32_value(1.0))]);
        client
            .send_to(&frame(CMD_SET, magic, 5, &body), server_addr)
            .expect("set");
        recv_command(&client, CMD_ACK);
        wait_for(|| gate.started.load(Ordering::SeqCst) == 1);

        // A state fetch asks for the barrier while the apply is still
        // blocked.  It must not pass until the applied record is logged.
        let (done_tx, done_rx) = mpsc::channel();
        let fetch_barrier = Arc::clone(&barrier);
        let fetch = std::thread::spawn(move || {
            let reached = fetch_barrier.wait();
            let _ = done_tx.send(reached);
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the barrier passed while the apply was still running"
        );

        release_tx.send(()).expect("release the apply");
        // Wake the receive loop so it drains the apply outcome.
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&client, CMD_METERS);
        assert!(
            done_rx.recv_timeout(Duration::from_millis(1000)).unwrap(),
            "the barrier timed out after the apply completed"
        );
        fetch.join().expect("fetch thread");

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_heartbeat_reuses_a_real_meter_body_while_the_backend_is_busy() {
        use crate::record::f32_value;

        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: std::sync::atomic::AtomicUsize::new(0),
            release: Mutex::new(release_rx),
            applied: Mutex::new(Vec::new()),
        });
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(GatedBackend {
                inner: crate::backend::BlobBackend::empty(),
                gate: Arc::clone(&gate),
            })));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(1000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic = [0x5a, 0x12, 0x34];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        let expected = meter::word(-6.0, -3.0, false);
        let mut buf = vec![0u8; MAX_DATAGRAM];

        // The startup cache is a real reading, not the zero placeholder.
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        let (len, _) = client.recv_from(&mut buf).expect("first meter frame");
        assert_eq!(buf[0], CMD_METERS);
        assert_eq!(len, meter::FRAME_LEN);
        assert_eq!(
            u32::from_le_bytes(buf[12..16].try_into().unwrap()),
            expected
        );

        // Block the backend in an apply.  A heartbeat still answers with the
        // last real body; it must not fabricate a zero frame.
        let body = encode_records(&[([0x11, 0, 0, 0xb0], f32_value(1.0))]);
        client
            .send_to(&frame(CMD_SET, magic, 5, &body), server_addr)
            .expect("set");
        recv_command(&client, CMD_ACK);
        wait_for(|| gate.started.load(Ordering::SeqCst) == 1);

        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat while busy");
        let (len, _) = client.recv_from(&mut buf).expect("meter frame while busy");
        assert_eq!(buf[0], CMD_METERS);
        assert_eq!(len, meter::FRAME_LEN);
        assert_eq!(
            u32::from_le_bytes(buf[12..16].try_into().unwrap()),
            expected,
            "a heartbeat sent a synthetic meter body"
        );

        release_tx.send(()).expect("release the apply");
        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_device_change_reaches_every_session() {
        use crate::record::f32_value;

        let changes = Arc::new(Mutex::new(Vec::new()));
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(PollingBackend {
                inner: crate::backend::BlobBackend::empty(),
                changes: Arc::clone(&changes),
            })));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let first = UdpSocket::bind("127.0.0.1:0").expect("first socket");
        let second = UdpSocket::bind("127.0.0.1:0").expect("second socket");
        for client in [&first, &second] {
            client
                .set_read_timeout(Some(Duration::from_millis(1000)))
                .expect("client timeout");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let first_magic = [0x5a, 0x77, 0x88];
        let second_magic = [0x5a, 0x79, 0x8a];
        register(&remote, first_magic);
        register(&remote, second_magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });
        let key = [0x41, 0, 0, 0xb0];

        // Both clients have a session.
        first
            .send_to(&frame(CMD_HEARTBEAT, first_magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&first, CMD_METERS);
        second
            .send_to(
                &frame(CMD_HEARTBEAT, second_magic, 0, &[]),
                server_addr,
            )
            .expect("heartbeat");
        recv_command(&second, CMD_METERS);

        // A device-originated change is one shared record.  The poll runs on
        // a heartbeat and appends it to every session's change log.
        std::thread::sleep(Duration::from_millis(150));
        changes
            .lock()
            .expect("poll changes")
            .push((key, f32_value(1.0)));
        second
            .send_to(
                &frame(CMD_HEARTBEAT, second_magic, 0, &[]),
                server_addr,
            )
            .expect("heartbeat");
        recv_command(&second, CMD_METERS);
        let (delta, records) = recv_command(&second, CMD_DELTA);
        assert_eq!(records, vec![(key, f32_value(1.0))]);
        second
            .send_to(
                &frame(CMD_DELTA_ACK, second_magic, delta.sequence, &[]),
                server_addr,
            )
            .expect("delta ack");

        first
            .send_to(&frame(CMD_HEARTBEAT, first_magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&first, CMD_METERS);
        let (delta, records) = recv_command(&first, CMD_DELTA);
        assert_eq!(records, vec![(key, f32_value(1.0))]);
        first
            .send_to(
                &frame(CMD_DELTA_ACK, first_magic, delta.sequence, &[]),
                server_addr,
            )
            .expect("delta ack");

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_stale_heartbeat_is_closed_and_a_stale_set_is_dropped() {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(crate::backend::BlobBackend::empty())));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(300)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let live = [0x5a, 0x10, 0x20];
        register(&remote, live);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        // A heartbeat with a stale nonce is answered with a session close
        // carrying that nonce, so an already-running client refetches the
        // state and registers under a new nonce instead of waiting for its
        // watchdog.
        let stale = [0x5a, 0x30, 0x40];
        client
            .send_to(&frame(CMD_HEARTBEAT, stale, 0, &[]), server_addr)
            .expect("stale heartbeat");
        let (close, _) = recv_command(&client, CMD_SESSION_CLOSE);
        assert_eq!(close.magic, stale, "the close carries the stale nonce");

        // A stale parameter set is dropped without a reply and not applied.
        let mut body = Vec::new();
        body.extend_from_slice(&[0x00, 0x09, 0x08, 0xc0]);
        body.extend_from_slice(&1.0f32.to_le_bytes());
        client
            .send_to(&frame(CMD_SET, stale, 1, &body), server_addr)
            .expect("stale set");
        expect_no_frame(&client);

        client
            .send_to(&frame(CMD_HEARTBEAT, live, 0, &[]), server_addr)
            .expect("live heartbeat");
        recv_command(&client, CMD_METERS);

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn an_idle_session_expires_while_another_client_talks() {
        // The expiry sweep must not depend on a receive timeout: a second
        // client's heartbeat stream keeps resetting the server's read
        // timeout, and an idle session must still expire.
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(crate::backend::BlobBackend::empty())));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client_a = UdpSocket::bind("127.0.0.1:0").expect("client a socket");
        let client_b = UdpSocket::bind("127.0.0.1:0").expect("client b socket");
        client_b
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("client b timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic_a = [0x5a, 0x51, 0x52];
        let magic_b = [0x5a, 0x53, 0x54];
        register(&remote, magic_a);
        register(&remote, magic_b);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        client_a
            .send_to(&frame(CMD_HEARTBEAT, magic_a, 0, &[]), server_addr)
            .expect("client a heartbeat");
        recv_command(&client_a, CMD_METERS);

        let b_socket = client_b.try_clone().expect("client b clone");
        let b_stop = Arc::new(AtomicBool::new(false));
        let b_thread_stop = Arc::clone(&b_stop);
        let b_thread = std::thread::spawn(move || {
            let mut buf = vec![0u8; MAX_DATAGRAM];
            while !b_thread_stop.load(Ordering::Relaxed) {
                let _ =
                    b_socket.send_to(&frame(CMD_HEARTBEAT, magic_b, 0, &[]), server_addr);
                let _ = b_socket.recv_from(&mut buf);
                std::thread::sleep(Duration::from_millis(50));
            }
        });

        // Client a stays silent while client b talks.  The server must
        // still expire a's session and close it.
        client_a
            .set_read_timeout(Some(Duration::from_secs(6)))
            .expect("client a timeout");
        let mut buf = vec![0u8; MAX_DATAGRAM];
        loop {
            let (len, _) = client_a
                .recv_from(&mut buf)
                .expect("session close for the idle client");
            let parsed = header(&buf[..len]).expect("close header");
            if parsed.command == CMD_SESSION_CLOSE {
                assert_eq!(parsed.magic, magic_a);
                break;
            }
        }

        b_stop.store(true, Ordering::SeqCst);
        b_thread.join().expect("client b thread");
        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_device_switch_closes_live_sessions() {
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(crate::backend::BlobBackend::empty())));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(1000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let remote = test_remote();
        let magic = [0x5a, 0x33, 0x44];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_epoch = Arc::clone(&epoch);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                Some(server_epoch),
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        // Open a session with a heartbeat.
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&client, CMD_METERS);

        // A switch must close the live session.  The datagram that wakes the
        // loop belongs to the old device and is dropped.
        epoch.fetch_add(1, Ordering::SeqCst);
        client
            .send_to(&frame(CMD_DELTA_ACK, magic, 0, &[]), server_addr)
            .expect("wake datagram");
        recv_command(&client, CMD_SESSION_CLOSE);

        // The client fetches the state again, which allocates a new session
        // on the new device.  Its next heartbeat uses that entry.
        register(&remote, magic);
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&client, CMD_METERS);

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_shutdown_closes_every_live_session() {
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(2000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic = [0x5a, 0x71, 0x72];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                test_backend(),
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        recv_command(&client, CMD_METERS);

        stop.store(true, Ordering::SeqCst);
        // The loop wakes from its read timeout, closes the session, and
        // returns.
        recv_command(&client, CMD_SESSION_CLOSE);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_switch_drops_sets_already_queued_for_the_old_device() {
        use crate::record::f32_value;

        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: std::sync::atomic::AtomicUsize::new(0),
            release: Mutex::new(release_rx),
            applied: Mutex::new(Vec::new()),
        });
        let backend: Arc<Mutex<Box<dyn Backend>>> =
            Arc::new(Mutex::new(Box::new(GatedBackend {
                inner: crate::backend::BlobBackend::empty(),
                gate: Arc::clone(&gate),
            })));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(1000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let remote = test_remote();
        let magic = [0x5a, 0x55, 0x66];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_epoch = Arc::clone(&epoch);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                Some(server_epoch),
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });
        let old = [0x11, 0, 0, 0xb0];
        let new = [0x21, 0, 0, 0xb0];
        let send_set = |sequence: u16, record: Record| {
            let body = encode_records(&[record]);
            client
                .send_to(&frame(CMD_SET, magic, sequence, &body), server_addr)
                .expect("set");
        };

        send_set(5, (old, f32_value(1.0)));
        recv_command(&client, CMD_ACK);
        wait_for(|| gate.started.load(Ordering::SeqCst) == 1);
        send_set(6, (new, f32_value(1.0)));
        recv_command(&client, CMD_ACK);

        // The second set is already queued for the old device.  After the
        // switch it must be discarded, not written to the new backend.
        epoch.fetch_add(1, Ordering::SeqCst);
        release_tx.send(()).expect("release first apply");
        wait_for(|| gate.applied.lock().expect("applied log").len() == 1);
        std::thread::sleep(Duration::from_millis(100));
        let applied = gate.applied.lock().expect("applied log");
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0], vec![(old, f32_value(1.0))]);
        drop(applied);

        stop.store(true, Ordering::SeqCst);
        server_thread.join().expect("server thread");
    }

    #[test]
    fn a_full_state_resync_that_outgrows_one_frame_closes_the_session() {
        use crate::record::f32_value;
        use crate::remote_session::CHANGE_LOG_MAX;

        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        let target = client.local_addr().expect("client address");
        let remote = test_remote();
        let magic = [0x5a, 1, 2];
        let key = register(&remote, magic);

        // The model's complete state is larger than one delta frame.
        let mut blob = crate::backend::BlobBackend::empty();
        let model: Vec<Record> = (0..(DELTA_BODY_MAX / 8 + 1))
            .map(|index| {
                let record_key = [
                    (index & 0xff) as u8,
                    ((index >> 8) & 0xff) as u8,
                    1,
                    0xb0,
                ];
                (record_key, f32_value(index as f32))
            })
            .collect();
        blob.apply(&model);
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(blob)));

        // The session cursor falls behind the ring, so it cannot be brought
        // up to date from deltas.
        let old = ([0x11, 0, 0, 0xb0], f32_value(1.0));
        for _ in 0..=CHANGE_LOG_MAX {
            remote.lock().expect("remote sessions").record(&[old], None);
        }
        let mut session = blank_session(magic, 0);
        flush_outbox(&mut session, key, &remote, &backend);
        assert!(session.closed);
        assert!(session.pending.is_empty());
    }

    #[test]
    fn a_session_that_fell_behind_is_resynced_with_the_full_state() {
        use crate::record::f32_value;
        use crate::remote_session::CHANGE_LOG_MAX;
        use crate::state_map::channel_key;

        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("timeout");
        let target = client.local_addr().expect("client address");
        let remote = test_remote();
        let magic = [0x5a, 1, 2];
        let key = register(&remote, magic);
        let key_a = channel_key(0, 0, 0x0002, 0);
        let key_b = channel_key(0, 1, 0x0002, 0);
        let stale = [0x21, 0, 0, 0xb0];
        let mut buf = vec![0u8; MAX_DATAGRAM];

        let mut blob = crate::backend::BlobBackend::empty();
        blob.apply(&[
            (key_a, f32_value(1.0)),
            (key_b, f32_value(0.0)),
            (SEQUENCE_KEY, f32_value(41.0)),
            (SESSION_ID_KEY, f32_value(7.0)),
        ]);
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(blob)));

        // The ring holds more changes than the session can receive.
        for _ in 0..=CHANGE_LOG_MAX {
            remote
                .lock()
                .expect("remote sessions")
                .record(&[(stale, f32_value(1.0))], None);
        }

        let mut session = blank_session(magic, 0);
        attach(&mut session, client.local_addr().unwrap());
        flush_outbox(&mut session, key, &remote, &backend);
        assert!(!session.closed);
        let (len, _) = client.recv_from(&mut buf).expect("resync delta");
        let records = decode_records(&buf[HEADER_LEN..len]);
        assert!(records.contains(&(key_a, f32_value(1.0))));
        assert!(records.contains(&(key_b, f32_value(0.0))));
        assert!(!records.iter().any(|(record_key, _)| *record_key == stale));
        assert!(!records.iter().any(|(record_key, _)| *record_key == SEQUENCE_KEY));
        assert!(!records
            .iter()
            .any(|(record_key, _)| *record_key == SESSION_ID_KEY));
        // The session continues from the end of the log.
        assert_eq!(
            remote.lock().expect("remote sessions").take_changes(key),
            Ok(Vec::new())
        );
    }

    #[test]
    fn a_session_takes_changes_once_and_waits_for_the_ack() {
        use crate::record::f32_value;
        use crate::state_map::channel_key;

        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("timeout");
        let target = client.local_addr().expect("client address");
        let remote = test_remote();
        let backend = test_backend();
        let magic = [0x5a, 1, 2];
        let key = register(&remote, magic);
        let mut session = blank_session(magic, 0);
        attach(&mut session, client.local_addr().unwrap());
        let key_a = channel_key(0, 0, 0x0002, 0);
        let key_b = channel_key(0, 1, 0x0002, 0);
        let mut buf = [0u8; 256];

        remote
            .lock()
            .expect("remote sessions")
            .record(&[(key_a, f32_value(1.0))], None);
        flush_outbox(&mut session, key, &remote, &backend);
        let (len, _) = client.recv_from(&mut buf).expect("first delta");
        assert_eq!(session.pending.len(), 1);
        assert!(len >= HEADER_LEN);
        let first = decode_records(&buf[HEADER_LEN..len]);
        assert_eq!(first, vec![(key_a, f32_value(1.0))]);

        remote
            .lock()
            .expect("remote sessions")
            .record(&[(key_b, f32_value(0.0))], None);
        flush_outbox(&mut session, key, &remote, &backend);
        assert!(client.recv_from(&mut buf).is_err(), "one delta in flight");

        let sequence = session.pending.front().expect("pending").sequence;
        session.acknowledge(sequence);
        flush_outbox(&mut session, key, &remote, &backend);
        let (len, _) = client.recv_from(&mut buf).expect("second delta");
        let records = decode_records(&buf[HEADER_LEN..len]);
        assert_eq!(records, vec![(key_b, f32_value(0.0))]);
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
    fn the_delta_sequence_is_twelve_bits() {
        let mut session = blank_session([0x5a, 1, 2], 0x0fff);
        assert_eq!(session.next_sequence(), 0);
        assert_eq!(session.next_sequence(), 1);
    }

    #[test]
    fn a_delta_acknowledgement_matches_the_twelve_bit_sequence() {
        let mut session = blank_session([0x5a, 1, 2], 0);
        session.queue_delta(0x0abc, vec![0]);
        session.acknowledge(0xfabc);
        assert!(session.pending.is_empty());
    }

    #[test]
    fn an_acknowledgement_clears_only_its_delta() {
        let mut session = blank_session([0x5a, 1, 2], 0);
        session.queue_delta(1, vec![0]);
        session.queue_delta(2, vec![0]);
        session.acknowledge(1);
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].sequence, 2);
    }

    #[test]
    fn a_delta_retry_uses_the_same_sequence_and_the_delta_command() {
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let peer = receiver.local_addr().unwrap();
        let magic = [0x5a, 1, 2];
        let mut session = blank_session(magic, 0);
        session.peer = peer;
        attach(&mut session, peer);
        session.queue_delta(7, vec![0]);
        // Five heartbeats pass; the sixth retransmits.
        for _ in 0..5 {
            tick_pending_delta(&mut session);
        }
        let mut buf = [0u8; 64];
        receiver.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert!(receiver.recv_from(&mut buf).is_err());
        tick_pending_delta(&mut session);
        let (len, _) = receiver.recv_from(&mut buf).unwrap();
        let parsed = header(&buf[..len]).unwrap();
        assert_eq!(parsed.command, CMD_DELTA);
        assert_eq!(parsed.sequence, 7);
        assert_eq!(session.pending.front().unwrap().retries, 1);
    }

    #[test]
    fn an_unacknowledged_delta_closes_the_session() {
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let peer = receiver.local_addr().unwrap();
        let magic = [0x5a, 1, 2];
        let mut session = blank_session(magic, 0);
        session.peer = peer;
        attach(&mut session, peer);
        session.queue_delta(9, vec![0]);
        session.pending.front_mut().unwrap().retries = DELTA_RETRY_MAX;
        session.pending.front_mut().unwrap().waits = DELTA_WAIT_MAX;
        tick_pending_delta(&mut session);
        // Exhaustion frees the session silently: no frame is sent.
        assert!(session.closed);
        assert!(session.silent_close);
        let mut buf = [0u8; 64];
        assert!(receiver.recv_from(&mut buf).is_err());
    }

    #[test]
    fn concatenated_frames_in_one_datagram_are_each_handled() {
        use crate::core_backend::CoreBackend;
        use totalcontrol_core::mock::MockDevice;

        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
            CoreBackend::new(MockDevice::open_ucx().expect("mock opens")),
        )));
        let server = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let server_addr = server.local_addr().expect("server address");
        let client = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        client
            .set_read_timeout(Some(Duration::from_millis(3000)))
            .expect("client timeout");
        let stop = Arc::new(AtomicBool::new(false));
        let save_now = Arc::new(AtomicBool::new(false));
        let remote = test_remote();
        let magic = [0x5a, 0x33, 0x44];
        register(&remote, magic);
        let server_remote = Arc::clone(&remote);
        let server_stop = Arc::clone(&stop);
        let server_thread = std::thread::spawn(move || {
            serve_with_stop(
                server,
                backend,
                server_remote,
                None,
                None,
                save_now,
                Some(server_stop),
                None,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                None,
            )
            .expect("server");
        });

        // One datagram carries a heartbeat and a registration set.
        let mut datagram = frame(CMD_HEARTBEAT, magic, 0, &[]);
        datagram.extend(frame(
            CMD_SET,
            magic,
            1,
            &encode_records(&[(SESSION_KEY, crate::record::f32_value(0.0))]),
        ));
        client.send_to(&datagram, server_addr).expect("send frames");
        let _ = recv_command(&client, CMD_METERS);
        let (ack, _) = recv_command(&client, CMD_ACK);
        assert_eq!(ack.sequence, 1);

        // Drain the registration echo so nothing is pending.
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        let _ = recv_command(&client, CMD_METERS);
        let (delta, _) = recv_command(&client, CMD_DELTA);
        client
            .send_to(
                &frame(CMD_DELTA_ACK, magic, delta.sequence, &[]),
                server_addr,
            )
            .expect("delta ack");

        // A set body that is not a multiple of eight bytes is acknowledged
        // and not applied: the next heartbeat answers meters only.
        let malformed = frame(CMD_SET, magic, 2, &[1, 2, 3, 4]);
        client.send_to(&malformed, server_addr).expect("send malformed");
        let (ack, _) = recv_command(&client, CMD_ACK);
        assert_eq!(ack.sequence, 2);
        client
            .send_to(&frame(CMD_HEARTBEAT, magic, 0, &[]), server_addr)
            .expect("heartbeat");
        let _ = recv_command(&client, CMD_METERS);
        client
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let mut buf = [0u8; 64];
        assert!(client.recv_from(&mut buf).is_err(), "no delta expected");

        stop.store(true, Ordering::Relaxed);
        let _ = server_thread.join();
    }

    #[test]
    fn the_receive_buffer_covers_a_large_set_frame() {
        assert!(MAX_DATAGRAM >= HEADER_LEN + 2000 * 8);
    }

    #[test]
    fn a_session_reply_goes_only_to_the_client() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let peer = client.local_addr().unwrap();

        let session = open_session_socket(&server, peer).expect("session socket");
        session.send(b"reply").unwrap();

        let mut buf = [0u8; 16];
        let (len, _) = client.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..len], b"reply");
        server
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(
            server.recv_from(&mut buf).is_err(),
            "the server read its own reply"
        );
    }
}
