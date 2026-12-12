//! The Remote client side: drive a running TotalMix FX.
//!
//! TotalMix FX is the server.  This module opens the HTTP requests, binds the
//! host port, registers the UDP session and writes set frames.  The session
//! nonce is the low 16 bits of the per-fetch state-session id, little-endian,
//! after the fixed `5a` byte.  See `docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::record::{
    decode_records, encode_records, f32_value, value_f32, Key, Record, Value, SEQUENCE_KEY,
    SESSION_ID_KEY,
};
use crate::udp;

/// One persistent HTTP connection to the Remote server.
///
/// Every `?t=all` request allocates one of ten per-device state sessions.
/// The pool returns a session after its 750-tick countdown.  A request when
/// the pool is full returns an empty body.  One connection serves every
/// request of a session; a failed exchange reconnects once.
struct HttpChannel {
    host: String,
    port: u16,
    /// Local address for the HTTP connection, when the client must present
    /// the same address it uses for the UDP session.
    bind: Option<SocketAddr>,
    stream: Mutex<Option<TcpStream>>,
}

impl HttpChannel {
    fn new(host: &str, port: u16) -> Self {
        Self::with_bind(host, port, None)
    }

    fn with_bind(host: &str, port: u16, bind: Option<SocketAddr>) -> Self {
        Self {
            host: host.to_string(),
            port,
            bind,
            stream: Mutex::new(None),
        }
    }

    /// One GET on the persistent connection.
    fn request(&self, path: &str) -> io::Result<Vec<u8>> {
        let mut slot = self
            .stream
            .lock()
            .map_err(|_| io::Error::other("HTTP lock"))?;
        let mut last = None;
        for _ in 0..2 {
            if slot.is_none() {
                match connect_tcp(self.bind, &self.host, self.port) {
                    Ok(stream) => {
                        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                        *slot = Some(stream);
                    }
                    Err(error) => {
                        last = Some(error);
                        continue;
                    }
                }
            }
            let stream = slot.as_mut().expect("stream is open");
            match self.exchange(stream, path) {
                Ok(body) => return Ok(body),
                Err(error) => {
                    *slot = None;
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or_else(|| io::Error::other("no HTTP request")))
    }

    fn exchange(&self, stream: &mut TcpStream, path: &str) -> io::Result<Vec<u8>> {
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {}:{}\r\n\r\n",
            self.host, self.port
        )?;
        stream.flush()?;

        let mut head = Vec::with_capacity(256);
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            head.push(byte[0]);
            if head.len() > 4096 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP head too long",
                ));
            }
        }
        let text = String::from_utf8_lossy(&head);
        if !text.starts_with("HTTP/1.1 200") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("HTTP status: {}", text.lines().next().unwrap_or("")),
            ));
        }
        let length = text
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no Content-length"))?;
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body)?;
        Ok(body)
    }
}

/// Open a TCP stream, optionally from a specific local address.
///
/// The Remote protocol keys a UDP session by client IPv4 and nonce.  A client
/// that binds a distinct loopback address must use the same address for its
/// HTTP state fetch and its UDP session, or the server allocates the state
/// session for one address and receives the registration from another.
fn connect_tcp(bind: Option<SocketAddr>, host: &str, port: u16) -> io::Result<TcpStream> {
    let Some(bind) = bind else {
        return TcpStream::connect((host, port));
    };
    use socket2::{Domain, Protocol, Socket, Type};

    let mut last = None;
    for address in (host, port).to_socket_addrs()? {
        let domain = if address.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let socket = match Socket::new(domain, Type::STREAM, Some(Protocol::TCP)) {
            Ok(socket) => socket,
            Err(error) => {
                last = Some(error);
                continue;
            }
        };
        if let Err(error) = socket.bind(&bind.into()) {
            last = Some(error);
            continue;
        }
        match socket.connect(&address.into()) {
            Ok(()) => return Ok(socket.into()),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::AddrNotAvailable, "no address to connect")
    }))
}

/// The device names and ids from `?t=deviceList`.
fn device_list(http: &HttpChannel) -> io::Result<Vec<(String, u64)>> {
    let body = http.request("/?t=deviceList")?;
    let value: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let list = value
        .as_array()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device list is not an array"))?;
    let mut devices = Vec::new();
    // TotalMix FX 2.x may return the names first and one server id last,
    // for example ["Fireface UCX (1)", "Fireface UC (1)", 492457910].
    // Older servers return name/id pairs.
    if let Some(id) = list.last().and_then(|value| value.as_u64()) {
        let names = &list[..list.len().saturating_sub(1)];
        if !names.is_empty() && names.iter().all(|value| value.is_string()) {
            for name in names {
                devices.push((name.as_str().unwrap_or("").to_string(), id));
            }
        }
    }
    if devices.is_empty() {
        for pair in list.chunks(2) {
            let name = pair
                .first()
                .and_then(|value| value.as_str())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device name missing"))?;
            let id = pair
                .get(1)
                .and_then(|value| value.as_u64())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device id missing"))?;
            devices.push((name.to_string(), id));
        }
    }
    if devices.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "device list is empty",
        ));
    }
    Ok(devices)
}

/// The request path of a device state: spaces become hyphens.
pub fn device_path(name: &str) -> String {
    let name = name.replace(' ', "-");
    format!("/totalmix/{name}?t=all")
}

/// The UDP session nonce: the low 16 bits of the state-session id.
pub fn nonce(state: &[Record]) -> io::Result<[u8; 3]> {
    let session = state
        .iter()
        .find(|(key, _)| *key == SESSION_ID_KEY)
        .map(|(_, value)| value_f32(value))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no session-id record"))?;
    let low = session as u32 as u16;
    let [lo, hi] = low.to_le_bytes();
    Ok([0x5a, lo, hi])
}

/// Fetch a device state, retrying while the server returns an empty body.
///
/// A full state-session pool returns an empty body.  A session returns after
/// its 750-tick countdown, which is about 26 s under the VM timer, so the
/// retry window is 35 s.
fn fetch_state(http: &HttpChannel, name: &str) -> io::Result<Vec<Record>> {
    let path = device_path(name);
    let deadline = Instant::now() + Duration::from_secs(35);
    let mut last: Option<io::Error> = None;
    loop {
        match http.request(&path) {
            Ok(body) if !body.is_empty() => {
                let state = decode_records(&body);
                if state.iter().any(|(key, _)| *key == SESSION_ID_KEY) {
                    return Ok(state);
                }
            }
            Ok(_) => {}
            Err(error) => match error.kind() {
                io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::UnexpectedEof
                | io::ErrorKind::TimedOut
                | io::ErrorKind::WouldBlock => last = Some(error),
                _ => return Err(error),
            },
        }
        if Instant::now() >= deadline {
            return Err(last.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "state has no session-id record",
                )
            }));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// A set frame waiting for its `0x09` acknowledgement.
struct PendingSet {
    sequence: u16,
}

/// A retransmit keeps the pending sequence and body.  The host acknowledges a
/// repeated sequence without applying it again.  Each attempt waits for its
/// `09` acknowledgement before the value is confirmed from the deltas.
const SET_ACK_TIMEOUT: Duration = Duration::from_millis(150);
/// The device write and its delta follow the set; allow for load.
const SET_CONFIRM_TIMEOUT: Duration = Duration::from_millis(3000);
/// Bounded attempts per record set.  Only a missing acknowledgement is
/// retried: an acknowledged frame is final.
const SET_MAX_ATTEMPTS: u32 = 16;
/// A set's effect can arrive in more than one delta.  TMFX 2.1 sends the
/// direct records in the first delta and a deferred derived record set (the
/// whole displayed channel strip, the split pans) up to about 150 ms later.
/// The effect is complete when the delta count has advanced and then stayed
/// still for this window.  This is a quiescence barrier, not a fixed wait:
/// it returns as soon as the stream drains.
pub const DELTA_SETTLE_QUIET: Duration = Duration::from_millis(120);
/// An acknowledged set that the host keeps produces no delta.  That is a
/// result, not a lost frame (the protocol retransmits an unacknowledged
/// delta).  This window bounds how long a no-change result waits for a first
/// delta before it is accepted.
pub const DELTA_ABSENCE_WAIT: Duration = Duration::from_millis(400);

/// How one set frame ended.
///
/// An acknowledged frame is never retried.  The host may keep a value it
/// already holds, and a lost delta looks like a kept value until the live
/// state is resynced, so the outcome separates the two cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOutcome {
    /// Every written record that differed from its pre-write value changed.
    Applied,
    /// The deltas did not confirm the set, the live state was replaced from
    /// the full state, and every changed record was then confirmed.
    AppliedAfterResync,
    /// The server acknowledged the set and kept every value it held.
    Unchanged,
    /// The server acknowledged the set and changed only some of the written
    /// records; the frame did not take effect as a whole.
    Partial,
}

/// Allocate a 12-bit sequence that is unique for the session.
fn next_sequence(counter: &AtomicU16) -> u16 {
    loop {
        let sequence = counter.fetch_add(1, Ordering::Relaxed) & 0x0fff;
        if sequence != 0 {
            return sequence;
        }
    }
}

/// Whether two record values agree within the record tolerance: equal, or
/// within 0.01 and 1e-5 relative.  A client confirms a write with this rule,
/// and a differential compares two endpoints with it.
pub fn value_matches(written: &Value, current: &Value) -> bool {
    if written == current {
        return true;
    }
    let written = value_f32(written);
    let current = value_f32(current);
    // Text records reinterpreted as floats are denormals; genuine numeric
    // near-zero values are normal numbers or exact zero.
    let both_numeric = (written == 0.0 || written.is_normal())
        && (current == 0.0 || current.is_normal());
    if !written.is_finite() || !current.is_finite() {
        return false;
    }
    let difference = (written - current).abs();
    if difference >= 0.01 {
        return false;
    }
    // Near-zero residuals (for example a computed pan of 2e-8 against an
    // exact 0.0) are the same served value: the host's own deadband is
    // orders of magnitude wider.  Compare those absolutely.
    if both_numeric && written.abs() < 1e-4 && current.abs() < 1e-4 {
        return true;
    }
    // A tolerance that is absolute alone would treat two different text
    // values as equal; require the values to agree relatively as well.
    let scale = written.abs().max(current.abs());
    scale == 0.0 || difference <= scale * 1e-5
}

/// The state shared between the client and its receive thread.
struct Shared {
    socket: Arc<UdpSocket>,
    /// The session that carries set frames.
    write_magic: Arc<RwLock<[u8; 3]>>,
    /// Every live session this client keeps alive.  A fetched state creates a
    /// new session; the previous ones stay as observers so a write by the
    /// newest session still reaches the live state.
    magics: Arc<Mutex<Vec<[u8; 3]>>>,
    target: String,
    live: Arc<Mutex<BTreeMap<Key, Value>>>,
    pending: Arc<Mutex<Option<PendingSet>>>,
    running: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    /// The nonces the server has acknowledged or sent a delta to.
    registered: Arc<Mutex<std::collections::BTreeSet<[u8; 3]>>>,
    closed: Arc<AtomicBool>,
    meters: Arc<Mutex<Option<Vec<u8>>>>,
    sequence: Arc<AtomicU16>,
    /// Counts every new `0b` delta applied to the live state.  A delta that
    /// repeats the last sequence for its nonce is a retransmit and does not
    /// advance the count.
    delta_serial: Arc<AtomicU64>,
    registration: Vec<u8>,
    /// The HTTP channel and device name, for the refetch that follows a
    /// session close or a watchdog expiry.
    http: Arc<HttpChannel>,
    device: String,
}

/// Run the session receive loop until the client drops or the server closes.
fn spawn_session(shared: Shared) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let Shared {
            socket,
            write_magic,
            magics,
            target,
            live,
            pending,
            running,
            ready,
            registered,
            closed,
            meters,
            sequence,
            delta_serial,
            registration,
            http,
            device,
        } = shared;
        let mut heartbeat_counter: u8 = 0;
        let mut last_delta: BTreeMap<[u8; 3], u16> = BTreeMap::new();
        // The watchdog counts ticks without a meter frame, a full state or
        // a delta; an acknowledgement does not clear it.  The first expiry
        // is 250 ticks at 30 ms; the counter then reloads to 51, so later
        // expiries take about 200 ticks.
        let mut last_activity = Instant::now();
        let mut watchdog_interval = Duration::from_millis(7500);
        let mut needs_refetch = false;
        // A delta can be larger than one MTU: a Total Reset changes every
        // record and arrives as one frame.  Size the read for the largest
        // UDP datagram rather than the usual set frame.
        let mut buf = vec![0u8; 65536];
        while running.load(Ordering::Relaxed) {
            // The Remote client timer is 10 ms and sends a heartbeat every
            // third tick (about 30 ms).  A meter frame or a state delta
            // resets the counter.  The heartbeat also refreshes the UDP
            // session entry, which the server frees after 2 s without a sent
            // frame.
            if heartbeat_counter == 0 {
                let sessions = magics
                    .lock()
                    .map(|magics| magics.clone())
                    .unwrap_or_default();
                for magic in sessions {
                    let _ =
                        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                }
                heartbeat_counter = 2;
            } else {
                heartbeat_counter -= 1;
            }
            while let Ok((len, _)) = socket.recv_from(&mut buf) {
                if len < udp::HEADER_LEN {
                    continue;
                }
                let length = u16::from_le_bytes([buf[6], buf[7]]) as usize;
                if length < udp::HEADER_LEN || length > len {
                    continue;
                }
                let frame_sequence = u16::from_le_bytes([buf[4], buf[5]]);
                let frame_magic = [buf[1], buf[2], buf[3]];
                match buf[0] {
                    udp::CMD_DELTA => {
                        ready.store(true, Ordering::Relaxed);
                        if let Ok(mut registered) = registered.lock() {
                            registered.insert(frame_magic);
                        }
                        last_activity = Instant::now();
                        let seen = last_delta.get(&frame_magic).copied();
                        if seen != Some(frame_sequence) {
                            last_delta.insert(frame_magic, frame_sequence);
                            if let Ok(mut state) = live.lock() {
                                for record in buf[udp::HEADER_LEN..length].chunks_exact(8) {
                                    let mut key = [0u8; 4];
                                    let mut value = [0u8; 4];
                                    key.copy_from_slice(&record[..4]);
                                    value.copy_from_slice(&record[4..8]);
                                    state.insert(key, value);
                                }
                            }
                            delta_serial.fetch_add(1, Ordering::Relaxed);
                        }
                        let _ = socket.send_to(
                            &udp::frame(udp::CMD_DELTA_ACK, frame_magic, frame_sequence, &[]),
                            &target,
                        );
                    }
                    udp::CMD_ACK => {
                        // An acknowledgement does not clear the watchdog.
                        // The only sets in flight before the client is
                        // constructed are registrations, so an
                        // acknowledgement marks the session live.  The host
                        // acknowledges the registration and sends no delta
                        // for it; a server that echoes the registration
                        // record also sends a delta.
                        ready.store(true, Ordering::Relaxed);
                        if let Ok(mut registered) = registered.lock() {
                            registered.insert(frame_magic);
                        }
                        let is_writer = write_magic
                            .read()
                            .map(|magic| *magic == frame_magic)
                            .unwrap_or(false);
                        if is_writer {
                            if let Ok(mut pending) = pending.lock() {
                                if pending
                                    .as_ref()
                                    .is_some_and(|set| set.sequence == frame_sequence)
                                {
                                    *pending = None;
                                }
                            }
                        }
                    }
                    udp::CMD_SESSION_CLOSE => {
                        // A close of an old observer session only retires
                        // that observer.  The write session's close means
                        // the server ended the session: refetch the state
                        // under a new nonce and register again, as the
                        // decoded client does on a 0x11 close.
                        let is_writer = write_magic
                            .read()
                            .map(|magic| *magic == frame_magic)
                            .unwrap_or(false);
                        if is_writer {
                            needs_refetch = true;
                            break;
                        }
                        if let Ok(mut magics) = magics.lock() {
                            magics.retain(|magic| *magic != frame_magic);
                        }
                    }
                    udp::CMD_METERS => {
                        last_activity = Instant::now();
                        heartbeat_counter = 0;
                        if let Ok(mut meters) = meters.lock() {
                            *meters = Some(buf[udp::HEADER_LEN..length].to_vec());
                        }
                    }
                    _ => {}
                }
            }
            // Watchdog: with no meter frame, full state or delta for one
            // interval, the session is dead to the server (its nonce has
            // no live entry).  Refetch the state under a new nonce and
            // register again, as the decoded client does from its fetch
            // state.  Re-registering on the old nonce would be dropped.
            if needs_refetch || last_activity.elapsed() >= watchdog_interval {
                needs_refetch = false;
                watchdog_interval = Duration::from_millis(6000);
                loop {
                    if !running.load(Ordering::Relaxed) {
                        break;
                    }
                    let refreshed = fetch_state(&http, &device)
                        .ok()
                        .and_then(|state| nonce(&state).ok().map(|magic| (state, magic)));
                    let Some((state, magic)) = refreshed else {
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    };
                    if let Ok(mut live) = live.lock() {
                        *live = state.iter().copied().collect();
                    }
                    if let Ok(mut writer) = write_magic.write() {
                        *writer = magic;
                    }
                    if let Ok(mut sessions) = magics.lock() {
                        *sessions = vec![magic];
                    }
                    if let Ok(mut pending) = pending.lock() {
                        *pending = None;
                    }
                    ready.store(false, Ordering::Relaxed);
                    let _ =
                        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                    let _ = socket.send_to(
                        &udp::frame(
                            udp::CMD_SET,
                            magic,
                            next_sequence(&sequence),
                            &registration,
                        ),
                        &target,
                    );
                    last_activity = Instant::now();
                    break;
                }
                if !running.load(Ordering::Relaxed) {
                    break;
                }
                continue;
            }
            thread::sleep(Duration::from_millis(10));
        }
    })
}

/// A live Remote client session.
pub struct Client {
    host: String,
    port: u16,
    /// The persistent HTTP connection: device list and device state.
    http: Arc<HttpChannel>,
    pub device: String,
    pub id: u64,
    state: Vec<Record>,
    /// The live state: the fetched blob plus every accepted delta.
    live: Arc<Mutex<BTreeMap<Key, Value>>>,
    /// The session that carries set frames.
    write_magic: Arc<RwLock<[u8; 3]>>,
    /// Every session whose deltas feed the live state.
    magics: Arc<Mutex<Vec<[u8; 3]>>>,
    socket: Arc<UdpSocket>,
    /// The 12-bit set sequence, shared with the receive thread so session
    /// re-registration also carries a new sequence.
    sequence: Arc<AtomicU16>,
    running: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    /// The nonces the server has acknowledged or sent a delta to.
    registered: Arc<Mutex<std::collections::BTreeSet<[u8; 3]>>>,
    /// The set frame that has not been acknowledged yet.
    pending: Arc<Mutex<Option<PendingSet>>>,
    /// The server closed the session with `0x11`.
    closed: Arc<AtomicBool>,
    /// The last meter frame body, for protocol inspection.
    meters: Arc<Mutex<Option<Vec<u8>>>>,
    /// Counts applied state deltas; a set's effect is complete when this has
    /// advanced and then stayed still for one deferral window.
    delta_serial: Arc<AtomicU64>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Client {
    /// Connect to a Remote server and register the UDP session.
    ///
    /// The UDP socket binds `host_port`; the Remote server accepts the
    /// session only from that port.
    pub fn connect(
        host: &str,
        port: u16,
        host_port: u16,
        device: Option<&str>,
    ) -> io::Result<Self> {
        Self::connect_with_wait(host, port, host_port, device, true)
    }

    /// [`Self::connect`] with the session wait under test control.
    pub fn connect_with_wait(
        host: &str,
        port: u16,
        host_port: u16,
        device: Option<&str>,
        wait_for_session: bool,
    ) -> io::Result<Self> {
        Self::connect_on_with_wait(
            host,
            port,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), host_port),
            device,
            wait_for_session,
        )
    }

    /// Connect with the client host port bound to a specific local address.
    ///
    /// The HTTP state fetch binds the same local IP on an ephemeral TCP port.
    /// A same-host client uses a distinct loopback address from the server
    /// and from any other Remote client.
    pub fn connect_on(
        host: &str,
        port: u16,
        bind: SocketAddr,
        device: Option<&str>,
    ) -> io::Result<Self> {
        Self::connect_on_with_wait(host, port, bind, device, true)
    }

    pub fn connect_on_with_wait(
        host: &str,
        port: u16,
        bind: SocketAddr,
        device: Option<&str>,
        wait_for_session: bool,
    ) -> io::Result<Self> {
        let http_bind = if bind.ip().is_unspecified() {
            None
        } else {
            Some(SocketAddr::new(bind.ip(), 0))
        };
        let http = Arc::new(HttpChannel::with_bind(host, port, http_bind));
        let devices = device_list(&http)?;
        let (name, id) = if let Some(wanted) = device {
            devices
                .into_iter()
                .find(|(name, _)| name == wanted)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("device {wanted} not offered"),
                    )
                })?
        } else {
            devices
                .into_iter()
                .next()
                .expect("device list is non-empty")
        };
        // A `?t=all` fetch allocates one state session and one UDP session
        // entry keyed by (nonce, client IPv4).  The UDP entry is freed after
        // 2 s without a sent frame, while the state session lives 750 server
        // ticks.  Register each nonce immediately after its fetch and keep it
        // alive from the session thread, so a slow second fetch cannot let
        // the observer entry expire before it is registered.
        let socket = Arc::new(UdpSocket::bind(bind)?);
        socket.set_nonblocking(true)?;
        let target = format!("{host}:{port}");
        let sequence = Arc::new(AtomicU16::new(1));
        let registration = {
            let mut body = Vec::from(udp::SESSION_KEY);
            body.extend_from_slice(&f32_value(0.0));
            body
        };
        let register = |magic: [u8; 3], registration_sequence: u16| -> io::Result<()> {
            socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
            socket.send_to(
                &udp::frame(
                    udp::CMD_SET,
                    magic,
                    registration_sequence,
                    &registration,
                ),
                &target,
            )?;
            Ok(())
        };

        let observer_state = fetch_state(&http, &name)?;
        let observer_magic = nonce(&observer_state)?;
        // Refresh the UDP entry for the freshly allocated observer session.
        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, observer_magic, 0, &[]), &target)?;

        let write_magic = Arc::new(RwLock::new(observer_magic));
        let magics = Arc::new(Mutex::new(vec![observer_magic]));
        let live: Arc<Mutex<BTreeMap<Key, Value>>> =
            Arc::new(Mutex::new(observer_state.iter().copied().collect()));
        let running = Arc::new(AtomicBool::new(true));
        let ready = Arc::new(AtomicBool::new(false));
        let registered: Arc<Mutex<std::collections::BTreeSet<[u8; 3]>>> =
            Arc::new(Mutex::new(std::collections::BTreeSet::new()));
        let pending: Arc<Mutex<Option<PendingSet>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let meters: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let delta_serial = Arc::new(AtomicU64::new(0));
        let thread = spawn_session(Shared {
            socket: Arc::clone(&socket),
            write_magic: Arc::clone(&write_magic),
            magics: Arc::clone(&magics),
            target: target.clone(),
            live: Arc::clone(&live),
            pending: Arc::clone(&pending),
            running: Arc::clone(&running),
            ready: Arc::clone(&ready),
            registered: Arc::clone(&registered),
            closed: Arc::clone(&closed),
            meters: Arc::clone(&meters),
            sequence: Arc::clone(&sequence),
            delta_serial: Arc::clone(&delta_serial),
            registration: registration.clone(),
            http: Arc::clone(&http),
            device: name.clone(),
        });

        // The observer session is live as soon as its registration is
        // acknowledged.  The thread keeps its UDP entry alive while the
        // writer state is fetched.
        let mut registration_sequences: BTreeMap<[u8; 3], u16> = BTreeMap::new();
        let observer_sequence = next_sequence(&sequence);
        registration_sequences.insert(observer_magic, observer_sequence);
        register(observer_magic, observer_sequence)?;

        let state = fetch_state(&http, &name)?;
        let writer_magic = nonce(&state)?;
        // Refresh the writer entry at once, then adopt it as the write nonce.
        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, writer_magic, 0, &[]), &target)?;
        if writer_magic != observer_magic {
            if let Ok(mut magics) = magics.lock() {
                magics.push(writer_magic);
            }
            if let Ok(mut write_magic) = write_magic.write() {
                *write_magic = writer_magic;
            }
            let writer_sequence = next_sequence(&sequence);
            registration_sequences.insert(writer_magic, writer_sequence);
            register(writer_magic, writer_sequence)?;
        }

        // A nonce is live on `09` or on its first delta.  Both the observer
        // and the writer nonce must be live before a write.
        let all_registered = || {
            let wanted = magics.lock().map(|magics| magics.clone()).unwrap_or_default();
            registered
                .lock()
                .map(|registered| wanted.iter().all(|magic| registered.contains(magic)))
                .unwrap_or(false)
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while wait_for_session && !all_registered() && Instant::now() < deadline {
            let wanted = magics.lock().map(|magics| magics.clone()).unwrap_or_default();
            for magic in wanted {
                if registered
                    .lock()
                    .map(|registered| registered.contains(&magic))
                    .unwrap_or(false)
                {
                    continue;
                }
                let registration_sequence = *registration_sequences
                    .entry(magic)
                    .or_insert_with(|| next_sequence(&sequence));
                // A retransmit keeps its sequence; the server recognises the
                // repeat and does not apply it twice.
                register(magic, registration_sequence)?;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if wait_for_session && !all_registered() {
            running.store(false, Ordering::Relaxed);
            let _ = thread.join();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the session registration was not acknowledged",
            ));
        }
        thread::sleep(Duration::from_millis(120));

        Ok(Self {
            host: host.to_string(),
            port,
            http,
            device: name,
            id,
            state,
            live,
            write_magic,
            magics,
            socket,
            sequence,
            running,
            ready,
            registered,
            pending,
            closed,
            meters,
            delta_serial,
            thread: Some(thread),
        })
    }

    /// The state the session started from.
    pub fn state(&self) -> &[Record] {
        &self.state
    }

    /// The write session's nonce, for diagnostics.
    pub fn nonce(&self) -> [u8; 3] {
        self.write_magic
            .read()
            .map(|magic| *magic)
            .unwrap_or([0x5a, 0, 0])
    }

    /// Whether the server closed the session with `0x11`.
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Whether the server acknowledged the session registration or sent its
    /// first state delta.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    /// Whether a set is still waiting for its `09` acknowledgement.
    pub fn has_pending_set(&self) -> bool {
        self.pending
            .lock()
            .map(|pending| pending.is_some())
            .unwrap_or(false)
    }

    /// The body of the last meter frame, without its header.
    pub fn meter_frame(&self) -> Option<Vec<u8>> {
        self.meters.lock().ok().and_then(|frame| frame.clone())
    }

    /// Fetch the full state with one HTTP request.
    ///
    /// This is used for the initial snapshot, for diagnostics, and to recover
    /// the live state when a delta is lost.  A successful fetch replaces the
    /// live state, so the client never mixes a stale delta into fresh truth.
    pub fn fetch_state(&self) -> io::Result<Vec<Record>> {
        let state = fetch_state(&self.http, &self.device)?;
        if let Ok(mut live) = self.live.lock() {
            live.clear();
            live.extend(state.iter().copied());
        }
        // The fetch allocated a new state session.  Move writes to its nonce
        // and keep the previous session as an observer, so later writes still
        // reach the live state through another session's delta.
        let magic = nonce(&state)?;
        if let Ok(mut write_magic) = self.write_magic.write() {
            *write_magic = magic;
        }
        if let Ok(mut magics) = self.magics.lock() {
            if !magics.contains(&magic) {
                magics.push(magic);
            }
            let excess = magics.len().saturating_sub(3);
            if excess > 0 {
                magics.drain(..excess);
            }
        }
        let target = format!("{}:{}", self.host, self.port);
        self.socket
            .send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
        let mut registration = Vec::from(udp::SESSION_KEY);
        registration.extend_from_slice(&f32_value(0.0));
        self.socket.send_to(
            &udp::frame(
                udp::CMD_SET,
                magic,
                next_sequence(&self.sequence),
                &registration,
            ),
            &target,
        )?;
        Ok(state)
    }

    /// Read one value from the live state (initial blob plus deltas).
    pub fn get(&self, key: Key) -> io::Result<Option<f32>> {
        Ok(self
            .live
            .lock()
            .map_err(|_| io::Error::other("live state lock"))?
            .get(&key)
            .map(value_f32))
    }

    /// Wait until the live state differs from a previous snapshot.
    ///
    /// This is the deterministic barrier for an observer session.  The
    /// server distributes a set to every session except the writer, so the
    /// observer receives the changed records as a delta.  No HTTP poll and
    /// no fixed settle are needed.
    pub fn wait_for_state_change(
        &self,
        before: &BTreeMap<Key, Value>,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(live) = self.live.lock() {
                if live.len() != before.len()
                    || live
                        .iter()
                        .any(|(key, value)| before.get(key) != Some(value))
                {
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The number of applied state deltas.  A retransmit of the last
    /// sequence for a nonce does not advance it.
    pub fn delta_count(&self) -> u64 {
        self.delta_serial.load(Ordering::Relaxed)
    }

    /// Wait for one action's delta stream to drain.
    ///
    /// Returns `(changed, elapsed)`: `changed` is whether a delta arrived
    /// after `mark`; `elapsed` is the time the barrier took.  A delta that
    /// arrived must be followed by [`DELTA_SETTLE_QUIET`] without another
    /// delta.  No delta is accepted after [`DELTA_ABSENCE_WAIT`], because the
    /// host keeps an unreachable or already-held value and then sends
    /// nothing.  `None` means the stream never drained within `timeout`.
    pub fn wait_for_settled(
        &self,
        mark: u64,
        timeout: Duration,
    ) -> Option<(bool, Duration)> {
        self.wait_for_settled_with(mark, DELTA_SETTLE_QUIET, DELTA_ABSENCE_WAIT, timeout)
    }

    /// [`Self::wait_for_settled`] with explicit quiet and absence windows.
    pub fn wait_for_settled_with(
        &self,
        mark: u64,
        quiet: Duration,
        absence: Duration,
        timeout: Duration,
    ) -> Option<(bool, Duration)> {
        let start = Instant::now();
        let mut seen = self.delta_serial.load(Ordering::Relaxed);
        let mut last_change = Instant::now();
        loop {
            let current = self.delta_serial.load(Ordering::Relaxed);
            if current != seen {
                seen = current;
                last_change = Instant::now();
            }
            if current == seen {
                let changed = seen > mark;
                let window = if changed { quiet } else { absence };
                if last_change.elapsed() >= window {
                    return Some((changed, start.elapsed()));
                }
            }
            if start.elapsed() >= timeout {
                return None;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The live state as records, in key order.
    ///
    /// This is what a client sees: the state blob at connect plus every
    /// accepted delta.  A differential reads it instead of fetching the full
    /// state after each action.
    pub fn snapshot(&self) -> io::Result<Vec<Record>> {
        let live = self
            .live
            .lock()
            .map_err(|_| io::Error::other("live state lock"))?;
        Ok(live.iter().map(|(key, value)| (*key, *value)).collect())
    }

    /// Send one set frame and wait only for its `09` acknowledgement.
    ///
    /// The origin session is not sent its own parameter delta.  A writer that
    /// only needs the server to accept the set must not confirm from its own
    /// live state; the observer session carries the changed records.
    pub fn send_set(&mut self, records: &[Record]) -> io::Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let target = format!("{}:{}", self.host, self.port);
        let body = encode_records(records);
        let sequence = next_sequence(&self.sequence);
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(PendingSet { sequence });
        }
        let magic = self
            .write_magic
            .read()
            .map(|magic| *magic)
            .map_err(|_| io::Error::other("write session lock"))?;
        let frame = udp::frame(udp::CMD_SET, magic, sequence, &body);
        for _ in 0..SET_MAX_ATTEMPTS {
            if let Err(error) = self.socket.send_to(&frame, &target) {
                if let Ok(mut pending) = self.pending.lock() {
                    *pending = None;
                }
                return Err(error);
            }
            if self.wait_for_ack(sequence) {
                if let Ok(mut pending) = self.pending.lock() {
                    *pending = None;
                }
                return Ok(());
            }
        }
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "set was not acknowledged",
        ))
    }

    /// Send one set and wait for the derived state to complete.
    ///
    /// The `09` acknowledgement completes the **primary** write.  TMFX then
    /// computes derived state (Main display, pair folds) and publishes it on
    /// the delta stream.  A caller that will read or gate on derived state
    /// must wait for that delta stream to quiesce; this method does so using
    /// the receiver's own completion evidence and returns whether any delta
    /// arrived.
    pub fn send_set_settled(&mut self, records: &[Record]) -> io::Result<(bool, Duration)> {
        let mark = self.delta_count();
        self.send_set(records)?;
        self.wait_for_settled(mark, Duration::from_secs(5))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the delta stream did not settle after the set",
                )
            })
    }

    /// Wait for the observer delta stream to quiesce, then fetch the state.
    ///
    /// This is the settled-read form.  The raw [`Self::fetch_state`] is the
    /// wire operation; use this one when the caller needs derived values that
    /// TMFX may still be computing.
    pub fn fetch_state_settled(&self) -> io::Result<Vec<Record>> {
        let mark = self.delta_count();
        let _ = self.wait_for_settled(mark, Duration::from_secs(5));
        self.fetch_state()
    }

    /// Write one or more records with one set frame and report the outcome.
    ///
    /// Set frames travel on the UDP channel.  The TCP connection carries
    /// HTTP requests only.  A retransmit is a `05` frame with the unchanged
    /// sequence; the host treats a repeated sequence as a retransmit, does
    /// not apply it again and still acknowledges it.  The set waits for the
    /// `09` acknowledgement, then for the `0b` deltas that carry each
    /// changed record.  Only a missing acknowledgement is retried.  An
    /// acknowledged set that the deltas do not confirm is resolved from the
    /// full state, because the host sends no second delta for a value it
    /// already holds.
    pub fn set_records(&mut self, records: &[Record]) -> io::Result<SetOutcome> {
        if records.is_empty() {
            return Ok(SetOutcome::Unchanged);
        }
        let target = format!("{}:{}", self.host, self.port);
        let body = encode_records(records);
        // A record whose value already equals the written value needs no
        // delta.  Every other record must differ from its pre-write value
        // once the write lands; the host may couple the final value, so the
        // check is that the record changed, not that it holds the raw write.
        let plan: Vec<(Key, Value)> = {
            let live = self
                .live
                .lock()
                .map_err(|_| io::Error::other("live state lock"))?;
            records
                .iter()
                .filter_map(|(key, value)| match live.get(key) {
                    Some(old) if !value_matches(value, old) => Some((*key, *old)),
                    _ => None,
                })
                .collect()
        };
        let sequence = next_sequence(&self.sequence);
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(PendingSet { sequence });
        }
        let magic = self
            .write_magic
            .read()
            .map(|magic| *magic)
            .map_err(|_| io::Error::other("write session lock"))?;
        let frame = udp::frame(udp::CMD_SET, magic, sequence, &body);
        for _ in 0..SET_MAX_ATTEMPTS {
            if let Err(error) = self.socket.send_to(&frame, &target) {
                if let Ok(mut pending) = self.pending.lock() {
                    *pending = None;
                }
                return Err(error);
            }
            if !self.wait_for_ack(sequence) {
                continue;
            }
            if plan.is_empty() {
                return Ok(SetOutcome::Unchanged);
            }
            if self.confirm(&plan) {
                return Ok(SetOutcome::Applied);
            }
            // A lost delta leaves the live map stale, and the host sends no
            // second delta for a value it already holds.  Read the full state
            // instead of resending the set.
            self.refresh_live().map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("set acknowledged but the state resync failed: {error}"),
                )
            })?;
            let (all, any) = self.plan_progress(&plan);
            return Ok(if all {
                SetOutcome::AppliedAfterResync
            } else if any {
                SetOutcome::Partial
            } else {
                SetOutcome::Unchanged
            });
        }
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "set was not acknowledged",
        ))
    }

    /// Wait for a `09` acknowledgement of `sequence`.
    fn wait_for_ack(&self, sequence: u16) -> bool {
        let deadline = Instant::now() + SET_ACK_TIMEOUT;
        while Instant::now() < deadline {
            let cleared = self
                .pending
                .lock()
                .map(|pending| {
                    pending
                        .as_ref()
                        .map_or(true, |set| set.sequence != sequence)
                })
                .unwrap_or(true);
            if cleared {
                return true;
            }
            if self.closed() {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// Whether every record that must change has changed, and whether any
    /// has.  A record that left the state counts as changed.
    fn plan_progress(&self, plan: &[(Key, Value)]) -> (bool, bool) {
        let Ok(live) = self.live.lock() else {
            return (false, false);
        };
        let mut all = true;
        let mut any = false;
        for (key, old) in plan {
            let changed = live
                .get(key)
                .map_or(true, |current| !value_matches(old, current));
            all &= changed;
            any |= changed;
        }
        (all, any)
    }

    /// Wait for the deltas to change every record that must change.
    fn confirm(&self, plan: &[(Key, Value)]) -> bool {
        let deadline = Instant::now() + SET_CONFIRM_TIMEOUT;
        loop {
            if self.plan_progress(plan).0 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Replace the live map with the full server state.
    fn refresh_live(&self) -> io::Result<()> {
        let state = self.fetch_state()?;
        let mut live = self
            .live
            .lock()
            .map_err(|_| io::Error::other("live state lock"))?;
        live.clear();
        live.extend(state);
        Ok(())
    }

    /// Write one record with a set frame.
    pub fn set(&mut self, key: Key, value: Value) -> io::Result<SetOutcome> {
        self.set_records(&[(key, value)])
    }

    /// Write a binary32 value.
    pub fn set_f32(&mut self, key: Key, value: f32) -> io::Result<SetOutcome> {
        self.set(key, f32_value(value))
    }

    /// Poll the state until the key reaches `value`.
    pub fn wait_for(&self, key: Key, value: f32, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(current) = self.get(key)? {
                if (current - value).abs() < 0.01 {
                    return Ok(true);
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
        Ok(false)
    }

    /// Write the live state blob to a file.
    pub fn dump_state(&self, path: &std::path::Path) -> io::Result<()> {
        let state = self
            .live
            .lock()
            .map_err(|_| io::Error::other("live state lock"))?;
        let mut out = Vec::with_capacity(state.len() * 8);
        for (key, value) in state.iter() {
            out.extend_from_slice(key);
            out.extend_from_slice(value);
        }
        std::fs::write(path, out)
    }
}

/// One scripted client write.
#[derive(Debug, Clone)]
pub struct ProbeStep {
    pub key: Key,
    pub value: f32,
    pub label: String,
}

/// The result of one scripted client write.
#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub step: ProbeStep,
    pub old: Option<f32>,
    pub confirmed: bool,
    pub restored: bool,
}

impl Client {
    /// Apply a list of one-shot writes, restoring each key afterwards.
    ///
    /// The probe keeps one Remote session open.  It skips keys that are
    /// absent from the server state and does not create new records.
    pub fn probe(
        &mut self,
        steps: &[ProbeStep],
        pause: Duration,
        hold: Duration,
    ) -> io::Result<Vec<ProbeResult>> {
        let mut results = Vec::with_capacity(steps.len());
        for step in steps {
            let old = self.get(step.key)?;
            let Some(old) = old else {
                results.push(ProbeResult {
                    step: step.clone(),
                    old: None,
                    confirmed: false,
                    restored: false,
                });
                continue;
            };
            let applied = self.set_f32(step.key, step.value).is_ok();
            let confirmed =
                applied && self.wait_for(step.key, step.value, Duration::from_millis(2500))?;
            if !hold.is_zero() {
                thread::sleep(hold);
            }
            // Restore even when the write was not confirmed.
            let restored = self.set_f32(step.key, old).is_ok()
                && self.wait_for(step.key, old, Duration::from_millis(2500))?;
            results.push(ProbeResult {
                step: step.clone(),
                old: Some(old),
                confirmed,
                restored,
            });
            thread::sleep(pause);
        }
        Ok(results)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_path_replaces_spaces() {
        assert_eq!(
            device_path("Fireface UCX (1)"),
            "/totalmix/Fireface-UCX-(1)?t=all"
        );
    }

    #[test]
    fn the_http_connection_binds_the_requested_local_address() {
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let port = listener.local_addr().expect("listener address").port();
        let accept = std::thread::spawn(move || {
            let (_stream, peer) = listener.accept().expect("accept");
            peer.ip()
        });
        let bind: SocketAddr = "127.0.0.2:0".parse().expect("bind address");
        let _stream = connect_tcp(Some(bind), "127.0.0.1", port).expect("connect");
        assert_eq!(
            accept.join().expect("accept thread"),
            "127.0.0.2".parse::<IpAddr>().expect("expected address")
        );
    }

    #[test]
    fn the_nonce_is_the_state_session_id() {
        let state = vec![(SESSION_ID_KEY, f32_value(10124.0))];
        assert_eq!(nonce(&state).unwrap(), [0x5a, 0x8c, 0x27]);
        let state = vec![(SESSION_ID_KEY, f32_value(10126.0))];
        assert_eq!(nonce(&state).unwrap(), [0x5a, 0x8e, 0x27]);
    }

    #[test]
    fn a_missing_session_id_is_an_error() {
        assert!(nonce(&[]).is_err());
    }

    #[test]
    fn a_value_matches_within_the_record_tolerance() {
        assert!(value_matches(&f32_value(-6.0), &f32_value(-6.0)));
        assert!(value_matches(&f32_value(-6.0), &f32_value(-6.00005)));
        assert!(!value_matches(&f32_value(-6.0), &f32_value(-5.0)));
        assert!(value_matches(b"Mix\0", b"Mix\0"));
        assert!(!value_matches(b"Mix\0", b"Mux\0"));
    }

    /// A server that acks and echoes every accepted set.
    struct FakeServer {
        addr: std::net::SocketAddr,
        sets: Arc<Mutex<Vec<(u16, Vec<Record>)>>>,
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl FakeServer {
        /// `drop_first` accepted sets are ignored without an acknowledgement.
        /// `echo` sends the changed records back as a delta.  `coupled`
        /// replaces the echoed value, as a host-side coupling does.
        fn start(drop_first: usize, echo: bool, coupled: Option<f32>) -> Self {
            let socket = UdpSocket::bind(("127.0.0.1", 0)).expect("bind fake server");
            socket
                .set_read_timeout(Some(Duration::from_millis(20)))
                .expect("server timeout");
            let addr = socket.local_addr().expect("server address");
            let sets = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let thread = {
                let sets = Arc::clone(&sets);
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    let mut delta_sequence = 0u16;
                    let mut buf = [0u8; 2048];
                    while !stop.load(Ordering::Relaxed) {
                        let Ok((len, peer)) = socket.recv_from(&mut buf) else {
                            continue;
                        };
                        if len < udp::HEADER_LEN || buf[0] != udp::CMD_SET {
                            continue;
                        }
                        let sequence = u16::from_le_bytes([buf[4], buf[5]]);
                        let records = decode_records(&buf[udp::HEADER_LEN..len]);
                        let accepted = {
                            let mut sets = sets.lock().expect("set log");
                            sets.push((sequence, records.clone()));
                            sets.len() > drop_first
                        };
                        if !accepted {
                            continue;
                        }
                        let magic = [buf[1], buf[2], buf[3]];
                        let ack = udp::frame(udp::CMD_ACK, magic, sequence, &[]);
                        let _ = socket.send_to(&ack, peer);
                        if echo {
                            let mut echoed = records.clone();
                            if let Some(coupled) = coupled {
                                for record in &mut echoed {
                                    record.1 = f32_value(coupled);
                                }
                            }
                            delta_sequence = delta_sequence.wrapping_add(1);
                            let delta = udp::frame(
                                udp::CMD_DELTA,
                                magic,
                                delta_sequence,
                                &encode_records(&echoed),
                            );
                            let _ = socket.send_to(&delta, peer);
                        }
                    }
                })
            };
            Self {
                addr,
                sets,
                stop,
                thread: Some(thread),
            }
        }
    }

    impl Drop for FakeServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn test_client(addr: std::net::SocketAddr, live: Vec<Record>) -> Client {
        let magic = [0x5a, 0x01, 0x02];
        let live: Arc<Mutex<BTreeMap<Key, Value>>> =
            Arc::new(Mutex::new(live.into_iter().collect()));
        let socket = Arc::new(UdpSocket::bind(("127.0.0.1", 0)).expect("client socket"));
        socket.set_nonblocking(true).expect("client nonblocking");
        let sequence = Arc::new(AtomicU16::new(1));
        let running = Arc::new(AtomicBool::new(true));
        let ready = Arc::new(AtomicBool::new(false));
        let registered: Arc<Mutex<std::collections::BTreeSet<[u8; 3]>>> =
            Arc::new(Mutex::new(std::collections::BTreeSet::new()));
        let pending: Arc<Mutex<Option<PendingSet>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let meters: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let delta_serial = Arc::new(AtomicU64::new(0));
        let write_magic = Arc::new(RwLock::new(magic));
        let magics = Arc::new(Mutex::new(vec![magic]));
        let thread = spawn_session(Shared {
            socket: Arc::clone(&socket),
            write_magic: Arc::clone(&write_magic),
            magics: Arc::clone(&magics),
            target: addr.to_string(),
            live: Arc::clone(&live),
            pending: Arc::clone(&pending),
            running: Arc::clone(&running),
            ready: Arc::clone(&ready),
            registered: Arc::clone(&registered),
            closed: Arc::clone(&closed),
            meters: Arc::clone(&meters),
            sequence: Arc::clone(&sequence),
            delta_serial: Arc::clone(&delta_serial),
            registration: Vec::new(),
            http: Arc::new(HttpChannel::new("127.0.0.1", addr.port())),
            device: "test".to_string(),
        });
        Client {
            host: "127.0.0.1".to_string(),
            port: addr.port(),
            http: Arc::new(HttpChannel::new("127.0.0.1", addr.port())),
            device: "test".to_string(),
            id: 0,
            state: Vec::new(),
            live,
            write_magic,
            magics,
            socket,
            sequence,
            running,
            ready,
            registered,
            pending,
            closed,
            meters,
            delta_serial,
            thread: Some(thread),
        }
    }

    #[test]
    fn a_set_is_retried_with_the_same_sequence_and_confirmed() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let server = FakeServer::start(2, true, None);
        let mut client = test_client(server.addr, vec![(key, f32_value(-12.0))]);
        let outcome = client.set_f32(key, -6.0).expect("confirmed set");
        assert_eq!(outcome, SetOutcome::Applied);
        let sets = server.sets.lock().expect("set log");
        assert_eq!(sets.len(), 3, "two drops then one accepted set");
        let sequences: std::collections::BTreeSet<u16> =
            sets.iter().map(|(sequence, _)| *sequence).collect();
        assert_eq!(sequences.len(), 1, "every attempt keeps the same sequence");
        assert!(sets.iter().all(|(_, records)| records.len() == 1));
        assert_eq!(client.get(key).unwrap(), Some(-6.0));
    }

    #[test]
    fn a_set_carries_pair_records_in_one_frame() {
        let server = FakeServer::start(0, true, None);
        let mut client = test_client(server.addr, Vec::new());
        let records = [
            ([0x00, 0x00, 0x40, 0x00], f32_value(1.0)),
            ([0x00, 0x00, 0x41, 0x00], f32_value(1.0)),
        ];
        client.set_records(&records).expect("confirmed pair set");
        let sets = server.sets.lock().expect("set log");
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].1, records.to_vec());
    }

    #[test]
    fn a_set_to_the_current_value_needs_no_delta() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let server = FakeServer::start(0, false, None);
        let mut client = test_client(server.addr, vec![(key, f32_value(-6.0))]);
        let outcome = client.set_f32(key, -6.0).expect("acknowledged set");
        assert_eq!(outcome, SetOutcome::Unchanged);
        assert_eq!(server.sets.lock().expect("set log").len(), 1);
    }

    #[test]
    fn a_coupled_final_value_confirms_the_set() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let server = FakeServer::start(0, true, Some(-20.0));
        let mut client = test_client(server.addr, vec![(key, f32_value(-12.0))]);
        let outcome = client
            .set_f32(key, -6.0)
            .expect("the record changed even though the host coupled its value");
        assert_eq!(outcome, SetOutcome::Applied);
        assert_eq!(client.get(key).unwrap(), Some(-20.0));
    }

    /// A host that serves the HTTP state and answers the UDP session on one
    /// port, as TotalMix FX does.
    struct FakeHost {
        port: u16,
        sets: Arc<Mutex<Vec<Vec<Record>>>>,
        connections: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        threads: Vec<thread::JoinHandle<()>>,
    }

    /// One TCP listener and one UDP socket on the same free port number.
    fn host_sockets() -> (std::net::TcpListener, UdpSocket) {
        for _ in 0..50 {
            let udp = UdpSocket::bind(("127.0.0.1", 0)).expect("udp bind");
            let port = udp.local_addr().expect("udp address").port();
            if let Ok(tcp) = std::net::TcpListener::bind(("127.0.0.1", port)) {
                return (tcp, udp);
            }
        }
        panic!("no port free for both TCP and UDP");
    }

    impl FakeHost {
        /// `apply` stores an accepted set in the served state.  `echo` sends
        /// the changed records back as a delta.
        fn start(state: Vec<Record>, apply: bool, echo: bool) -> Self {
            let (listener, socket) = host_sockets();
            listener.set_nonblocking(true).expect("listener mode");
            socket
                .set_read_timeout(Some(Duration::from_millis(20)))
                .expect("udp timeout");
            let port = socket.local_addr().expect("udp address").port();
            let state = Arc::new(Mutex::new(state));
            let apply = Arc::new(AtomicBool::new(apply));
            let echo = Arc::new(AtomicBool::new(echo));
            let sets = Arc::new(Mutex::new(Vec::new()));
            let connections = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));

            let http_thread = {
                let state = Arc::clone(&state);
                let connections = Arc::clone(&connections);
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let Ok((mut stream, _)) = listener.accept() else {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        };
                        connections.fetch_add(1, Ordering::Relaxed);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        // Serve every request on the connection, as the
                        // Remote server does.
                        loop {
                            let mut head = Vec::new();
                            let mut byte = [0u8; 1];
                            let mut closed = false;
                            while !head.ends_with(b"\r\n\r\n") && head.len() <= 4096 {
                                match stream.read(&mut byte) {
                                    Ok(1) => head.push(byte[0]),
                                    Ok(_) => {
                                        closed = true;
                                        break;
                                    }
                                    Err(error)
                                        if error.kind() == io::ErrorKind::WouldBlock
                                            || error.kind() == io::ErrorKind::TimedOut =>
                                    {
                                        // Idle between requests: keep the
                                        // connection open, as the host does.
                                        if stop.load(Ordering::Relaxed) {
                                            closed = true;
                                            break;
                                        }
                                    }
                                    Err(_) => {
                                        closed = true;
                                        break;
                                    }
                                }
                            }
                            if closed || head.is_empty() {
                                break;
                            }
                            let text = String::from_utf8_lossy(&head);
                            let body = if text.contains("deviceList") {
                                br#"["Test Device", 7]"#.to_vec()
                            } else {
                                let state = state.lock().expect("fake state");
                                encode_records(&state)
                            };
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-length: {}\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(&body).is_err() {
                                break;
                            }
                        }
                    }
                })
            };

            let udp_thread = {
                let state = Arc::clone(&state);
                let apply = Arc::clone(&apply);
                let echo = Arc::clone(&echo);
                let sets = Arc::clone(&sets);
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    let mut buf = vec![0u8; 65536];
                    let mut delta_sequence = 0u16;
                    while !stop.load(Ordering::Relaxed) {
                        let Ok((len, peer)) = socket.recv_from(&mut buf) else {
                            continue;
                        };
                        if len < udp::HEADER_LEN || buf[0] != udp::CMD_SET {
                            continue;
                        }
                        let magic = [buf[1], buf[2], buf[3]];
                        let sequence = u16::from_le_bytes([buf[4], buf[5]]);
                        let records = decode_records(&buf[udp::HEADER_LEN..len]);
                        sets.lock().expect("set log").push(records.clone());
                        if apply.load(Ordering::Relaxed) {
                            let mut state = state.lock().expect("fake state");
                            for (key, value) in &records {
                                if udp::is_session_record(key) {
                                    continue;
                                }
                                match state.iter_mut().find(|(existing, _)| existing == key) {
                                    Some(record) => record.1 = *value,
                                    None => state.push((*key, *value)),
                                }
                            }
                        }
                        let ack = udp::frame(udp::CMD_ACK, magic, sequence, &[]);
                        let _ = socket.send_to(&ack, peer);
                        if echo.load(Ordering::Relaxed) {
                            delta_sequence = delta_sequence.wrapping_add(1);
                            let delta = udp::frame(
                                udp::CMD_DELTA,
                                magic,
                                delta_sequence,
                                &encode_records(&records),
                            );
                            let _ = socket.send_to(&delta, peer);
                        }
                    }
                })
            };

            Self {
                port,
                sets,
                connections,
                stop,
                threads: vec![http_thread, udp_thread],
            }
        }

        fn connect(&self) -> Client {
            Client::connect_with_wait("127.0.0.1", self.port, 0, Some("Test Device"), true)
                .expect("session connects")
        }

        /// Accepted HTTP connections; one serves every request.
        fn connections(&self) -> usize {
            self.connections.load(Ordering::Relaxed)
        }

        /// The accepted set frames that write a parameter, excluding the
        /// session registrations.
        fn value_sets(&self) -> Vec<Vec<Record>> {
            self.sets
                .lock()
                .expect("set log")
                .iter()
                .filter(|records| {
                    records
                        .iter()
                        .any(|(key, _)| !udp::is_session_record(key))
                })
                .cloned()
                .collect()
        }
    }

    impl Drop for FakeHost {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            for thread in self.threads.drain(..) {
                let _ = thread.join();
            }
        }
    }

    #[test]
    fn the_registration_acknowledgement_marks_the_session_live() {
        let mut state: Vec<Record> = (0..400u16)
            .map(|index| {
                let [lo, hi] = index.to_le_bytes();
                ([0x00, lo, 0x10, hi], f32_value(index as f32))
            })
            .collect();
        state.push((SEQUENCE_KEY, f32_value(4096.0)));
        state.push((SESSION_ID_KEY, f32_value(3.0)));
        let host = FakeHost::start(state, true, false);
        let client = host.connect();
        // This host sends no registration delta; the acknowledgement alone
        // marks the session live.
        assert!(client.is_ready());
        assert_eq!(client.device, "Test Device");
        assert_eq!(client.id, 7);
        assert_eq!(client.state().len(), 402);
        assert_eq!(client.get(SEQUENCE_KEY).unwrap(), Some(4096.0));
        // The state is fetched again on the same connection.
        assert_eq!(client.fetch_state().expect("state refetched").len(), 402);
        assert_eq!(client.fetch_state().expect("state refetched").len(), 402);
        assert_eq!(host.connections(), 1, "one connection serves the session");
    }

    #[test]
    fn a_session_close_refetches_the_state_under_a_new_nonce() {
        use std::net::TcpListener;
        let (listener, udp) = host_sockets();
        listener.set_nonblocking(true).expect("listener mode");
        udp.set_read_timeout(Some(Duration::from_millis(20)))
            .expect("udp timeout");
        let port = udp.local_addr().expect("udp address").port();
        let fetches = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let http_thread = {
            let fetches = Arc::clone(&fetches);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    loop {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        let mut closed = false;
                        while !head.ends_with(b"\r\n\r\n") && head.len() <= 4096 {
                            match stream.read(&mut byte) {
                                Ok(1) => head.push(byte[0]),
                                _ => {
                                    closed = true;
                                    break;
                                }
                            }
                        }
                        if closed || head.is_empty() {
                            break;
                        }
                        let text = String::from_utf8_lossy(&head);
                        let body = if text.contains("deviceList") {
                            br#"["Test Device", 7]"#.to_vec()
                        } else {
                            // Each fetch allocates a new session id.
                            let id = fetches.fetch_add(1, Ordering::Relaxed) + 1;
                            encode_records(&[
                                (SEQUENCE_KEY, f32_value(1.0)),
                                (SESSION_ID_KEY, f32_value(id as f32)),
                            ])
                        };
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-length: {}\r\n\r\n",
                            body.len()
                        );
                        if stream.write_all(&body).is_err() {
                            break;
                        }
                    }
                }
            })
        };
        let udp_thread = {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let mut buf = vec![0u8; 65536];
                let mut closed_first = false;
                while !stop.load(Ordering::Relaxed) {
                    let Ok((len, peer)) = udp.recv_from(&mut buf) else {
                        continue;
                    };
                    if len < udp::HEADER_LEN || buf[0] != udp::CMD_SET {
                        continue;
                    }
                    let magic = [buf[1], buf[2], buf[3]];
                    let sequence = u16::from_le_bytes([buf[4], buf[5]]);
                    let _ = udp.send_to(&udp::frame(udp::CMD_ACK, magic, sequence, &[]), peer);
                    if !closed_first && magic == [0x5a, 2, 0] {
                        closed_first = true;
                        let _ =
                            udp.send_to(&udp::frame(udp::CMD_SESSION_CLOSE, magic, 0, &[]), peer);
                    }
                }
            })
        };

        let client =
            Client::connect_with_wait("127.0.0.1", port, 0, Some("Test Device"), true)
                .expect("session connects");
        // The server closed the writer session (id 2); the client
        // refetches, takes the new nonce from session 3 and registers again.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline
            && !(client.nonce() == [0x5a, 3, 0] && client.is_ready())
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(client.nonce(), [0x5a, 3, 0], "refetched under a new nonce");
        assert!(client.is_ready(), "registered again after the close");
        assert!(fetches.load(Ordering::Relaxed) >= 3);
        drop(client);
        stop.store(true, Ordering::Relaxed);
        let _ = http_thread.join();
        let _ = udp_thread.join();
    }

    #[test]
    fn a_set_whose_delta_was_lost_is_confirmed_from_the_full_state() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let host = FakeHost::start(
            vec![
                (SEQUENCE_KEY, f32_value(1.0)),
                (SESSION_ID_KEY, f32_value(3.0)),
                (key, f32_value(-12.0)),
            ],
            true,
            false,
        );
        let mut client = host.connect();
        let outcome = client.set_f32(key, -6.0).expect("the state was resynced");
        assert_eq!(outcome, SetOutcome::AppliedAfterResync);
        assert_eq!(client.get(key).unwrap(), Some(-6.0));
        assert_eq!(host.value_sets().len(), 1);
    }

    #[test]
    fn an_acknowledged_set_that_keeps_the_value_is_not_retried() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let host = FakeHost::start(
            vec![
                (SEQUENCE_KEY, f32_value(1.0)),
                (SESSION_ID_KEY, f32_value(3.0)),
                (key, f32_value(-12.0)),
            ],
            false,
            false,
        );
        let mut client = host.connect();
        let outcome = client.set_f32(key, -6.0).expect("acknowledged set");
        assert_eq!(outcome, SetOutcome::Unchanged);
        assert_eq!(client.get(key).unwrap(), Some(-12.0));
        assert_eq!(
            host.value_sets().len(),
            1,
            "an acknowledged set is final"
        );
    }

    #[test]
    fn a_delta_larger_than_a_read_buffer_reaches_the_live_state() {
        let peer = UdpSocket::bind(("127.0.0.1", 0)).expect("peer");
        let client = test_client(peer.local_addr().expect("peer address"), Vec::new());
        let records: Vec<Record> = (0..400u16)
            .map(|index| {
                let [lo, hi] = index.to_le_bytes();
                ([0x00, lo, 0x20, hi], f32_value(index as f32))
            })
            .collect();
        let body = encode_records(&records);
        assert!(body.len() > 2048, "the delta outgrows a usual read buffer");
        peer.send_to(
            &udp::frame(udp::CMD_DELTA, client.nonce(), 1, &body),
            client.socket.local_addr().expect("client address"),
        )
        .expect("delta sent");
        let last = records[records.len() - 1].0;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && client.get(last).unwrap().is_none() {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            client.get(last).unwrap(),
            Some((records.len() - 1) as f32),
            "the whole delta is applied"
        );
    }

    #[test]
    fn a_state_fetch_waits_while_the_host_pool_is_full() {
        let listener =
            std::net::TcpListener::bind(("127.0.0.1", 0)).expect("test listener");
        let port = listener.local_addr().expect("listener address").port();
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&requests);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let state = encode_records(&[
                (SEQUENCE_KEY, f32_value(7.0)),
                (SESSION_ID_KEY, f32_value(3.0)),
            ]);
            let mut served = 0;
            loop {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    match stream.read(&mut byte) {
                        Ok(1) => {
                            head.push(byte[0]);
                            if head.ends_with(b"\r\n\r\n") {
                                break;
                            }
                        }
                        _ => return,
                    }
                }
                seen.fetch_add(1, Ordering::Relaxed);
                served += 1;
                let body: &[u8] = if served <= 2 { &[] } else { &state };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-length: {}\r\n\r\n",
                    body.len()
                )
                .expect("header");
                stream.write_all(body).expect("body");
            }
        });
        let http = HttpChannel::new("127.0.0.1", port);
        let records = fetch_state(&http, "Test Device").expect("state after the pool frees");
        assert_eq!(records.len(), 2);
        assert_eq!(requests.load(Ordering::Relaxed), 3);
        drop(http);
        server.join().expect("server");
    }

    #[test]
    fn an_acknowledgement_marks_the_session_ready_without_a_delta() {
        let peer = UdpSocket::bind(("127.0.0.1", 0)).expect("peer");
        let client = test_client(peer.local_addr().expect("peer address"), Vec::new());
        assert!(!client.is_ready());
        peer.send_to(
            &udp::frame(udp::CMD_ACK, client.nonce(), 1, &[]),
            client.socket.local_addr().expect("client address"),
        )
        .expect("acknowledgement sent");
        let deadline = Instant::now() + Duration::from_secs(1);
        while !client.is_ready() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(client.is_ready());
    }
}
