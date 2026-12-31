//! The HTTP requests the Remote client makes, and the TCP control
//! fallback channel.
//!
//! Requests arrive on a persistent connection: a request line, headers
//! and an empty line, answered by a `Content-length` body.  A connection
//! whose first bytes are a control frame instead carries set frames until
//! it closes; those sets go through the same session gate and change log
//! as the UDP channel.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, warn};

use crate::backend::Backend;
use crate::record::{decode_records, encode_records};
use crate::remote_session::{ApplyBarrier, RemoteSessions};
use crate::udp;

/// Bytes of request head the server will read before giving up.
const MAX_HEAD: usize = 4096;

/// The largest TCP control frame the server will read.
const MAX_CONTROL: usize = 65535;

/// How long the server waits for the rest of an HTTP request or control
/// frame.  A client that opens a connection and sends no request must not
/// hold the thread, and a controls write must not wait for an HTTP header.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// The most TCP connections the server holds at once.
const MAX_CONNECTIONS: usize = 100;

/// One live TCP control session.
struct ControlSession {
    magic: [u8; 3],
    stream: TcpStream,
}

/// The live TCP control sessions.
///
/// The Remote client keeps its registration on a TCP control connection.
/// The UDP channel closes with `0x11`; the TCP channel must close with the
/// same frame before the process exits, or the client keeps the dead
/// connection and never registers against the next server start.
pub struct ControlRegistry {
    sessions: std::collections::HashMap<u64, ControlSession>,
    next: u64,
}

impl Default for ControlRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlRegistry {
    pub fn new() -> Self {
        Self {
            sessions: std::collections::HashMap::new(),
            next: 0,
        }
    }

    /// Remember a control connection once its first frame supplies the nonce.
    fn register(&mut self, stream: &TcpStream, magic: [u8; 3]) -> Option<u64> {
        let stream = stream.try_clone().ok()?;
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.sessions.insert(id, ControlSession { magic, stream });
        Some(id)
    }

    fn update(&mut self, id: u64, magic: [u8; 3]) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.magic = magic;
        }
    }

    /// Remove one session and close it with `0x11`.
    fn remove(&mut self, id: u64) {
        if let Some(session) = self.sessions.remove(&id) {
            let close = udp::frame(udp::CMD_SESSION_CLOSE, session.magic, 0, &[]);
            let mut stream = &session.stream;
            let _ = stream.write_all(&close);
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
    }

    /// Close every live control session with `0x11`, then close its write
    /// side so the client reads end-of-stream after the frame.
    pub fn close_all(&mut self) {
        for (_, session) in self.sessions.drain() {
            let close = udp::frame(udp::CMD_SESSION_CLOSE, session.magic, 0, &[]);
            let mut stream = &session.stream;
            let _ = stream.write_all(&close);
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
    }
}

/// The device the server offers.
#[derive(Clone, Debug)]
pub struct Device {
    /// Device name as it appears in the list.
    pub name: String,
    /// Device id, which the client uses to notice a state reload.
    pub id: u32,
}

impl Device {
    /// The device list body: a JSON array of name and id.
    pub fn list_body(&self) -> String {
        format!("[\"{}\",{}]", escape_json(&self.name), self.id)
    }
}

/// Escape the characters that matter inside a JSON string.
fn escape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

/// The request path of a request line, without the leading slash.
pub fn request_path(line: &str) -> Option<&str> {
    let mut parts = line.split(' ');
    let method = parts.next()?;
    let path = parts.next()?;
    if method != "GET" {
        return None;
    }
    Some(path.trim_start_matches('/'))
}

/// The reply while TD holds no unit.
const UNAVAILABLE: &[u8] =
    b"HTTP/1.1 503 Service Unavailable\r\nContent-length: 0\r\n\r\n";

/// A response with a body, framed the way the client reads it.
pub fn response(body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-length: {}\r\n\r\n", body.len());
    let mut out = Vec::with_capacity(head.len() + body.len());
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(body);
    out
}

/// Whether the request asks for a device state.
///
/// The Remote client uses `?t=all` or `?t=all<id>`.  `?level`, `?new` and
/// `?set` are not state requests and get the empty reply.
pub fn wants_state(path: &str) -> bool {
    path.starts_with("totalmix/") && path.contains("?t=all")
}

/// The device name in a `totalmix/<name>?t=...` request.
fn state_device_name(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("totalmix/")?;
    rest.split('?').next()
}

/// Whether a state request names the device the server serves.
///
/// The client writes the device name with spaces replaced by hyphens.  A name
/// the server does not serve must not receive the served unit's state: the
/// client keeps the names it has seen before, and without this check a stale
/// name shows the live unit under the wrong title.
pub fn state_request_matches(path: &str, device_name: &str) -> bool {
    let Some(requested) = state_device_name(path) else {
        return false;
    };
    requested == device_name.replace(' ', "-")
}

/// Whether the first bytes are a TCP control frame rather than HTTP.
///
/// A TCP control frame carries a command byte first.  The three magic
/// bytes are chosen by the client for the session and echoed by the
/// server, so they are not a fixed value.  HTTP starts with an ASCII
/// method, which is outside the command set.
fn is_control_frame(head: &[u8]) -> bool {
    head.first().is_some_and(|command| {
        matches!(
            *command,
            udp::CMD_SET | udp::CMD_HEARTBEAT | udp::CMD_DELTA_ACK
        )
    })
}

/// Read more bytes into `head`, up to `wanted`.
fn read_more(stream: &mut TcpStream, head: &mut Vec<u8>, wanted: usize, chunk: &mut [u8]) -> bool {
    while head.len() < wanted {
        match stream.read(chunk) {
            Ok(0) => return false,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return false,
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => return false,
            Err(_) => return false,
        }
    }
    true
}

/// The control connection stays open while the client sends heartbeats.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

/// Read and apply TCP control frames until the client closes the connection.
///
/// The client keeps the control connection open and sends heartbeats on it.
/// Closing after the first frame makes the client drop the session after
/// about one second, so the loop is the session lifetime.
fn handle_control(
    stream: &mut TcpStream,
    backend: &Arc<Mutex<Box<dyn Backend>>>,
    head: &mut Vec<u8>,
    peer: &str,
    peer_ip: IpAddr,
    opened: Instant,
    control: &Arc<Mutex<ControlRegistry>>,
    remote: &Arc<Mutex<RemoteSessions>>,
) {
    let _ = stream.set_read_timeout(Some(CONTROL_TIMEOUT));
    let mut chunk = [0u8; 2048];
    let mut frames = 0u32;
    let mut delta_sequence = 0u16;
    let mut session = None;
    loop {
        if !read_more(stream, head, udp::HEADER_LEN, &mut chunk) {
            break;
        }
        let Some(parsed) = udp::header(head) else {
            break;
        };
        let length = parsed.length as usize;
        if length < udp::HEADER_LEN || length > MAX_CONTROL {
            warn!("bad control frame length {length} from {peer}");
            break;
        }
        if !read_more(stream, head, length, &mut chunk) {
            break;
        }
        if let Ok(mut registry) = control.lock() {
            match session {
                Some(id) => registry.update(id, parsed.magic),
                None => session = registry.register(stream, parsed.magic),
            }
        }
        frames = frames.wrapping_add(1);
        if parsed.command == udp::CMD_SET {
            // The control channel takes the same session gate as UDP: the
            // frame's nonce and the connection's IPv4 address must name a
            // live UDP session entry.  Anything else is dropped silently.
            let key = crate::remote_session::ClientKey {
                ip: peer_ip,
                nonce: u16::from_le_bytes([parsed.magic[1], parsed.magic[2]]),
            };
            let live = parsed.magic[0] == 0x5a
                && remote
                    .lock()
                    .map(|remote| remote.contains(key))
                    .unwrap_or(false);
            if !live {
                debug!("tcp set from {peer} has no live session; dropped");
                head.drain(..length);
                continue;
            }
            let rights = remote
                .lock()
                .map(|remote| remote.udp_rights(key))
                .unwrap_or(crate::tcs_settings::Rights::Full);
            let writes: Vec<_> = decode_records(&head[udp::HEADER_LEN..length])
                .into_iter()
                .filter(|record| crate::link::record_allowed(record, &rights))
                .collect();
            let delta = match backend.lock() {
                Ok(mut backend) => udp::apply_set(&mut **backend, &writes),
                Err(_) => Vec::new(),
            };
            debug!(
                "tcp set {} record(s), {} echoed",
                writes.len(),
                delta.len()
            );
            // Record the parameter changes in the shared change log so
            // UDP sessions receive them, in apply order.
            let parameters: Vec<_> = delta
                .iter()
                .filter(|(record_key, _)| !udp::is_session_record(record_key))
                .copied()
                .collect();
            if !parameters.is_empty() {
                let direct: Vec<_> = writes
                    .iter()
                    .filter(|(record_key, _)| !udp::is_session_record(record_key))
                    .map(|(record_key, _)| *record_key)
                    .collect();
                if let Ok(mut remote) = remote.lock() {
                    remote.record_apply(&parameters, key.nonce, &direct);
                }
            }
            // Mirror the UDP channel: acknowledge the write, then echo the
            // session registration and the changed records.  A client that
            // waits for the registration echo drops the session otherwise.
            let ack = udp::frame(udp::CMD_ACK, parsed.magic, parsed.sequence, &[]);
            let _ = stream.write_all(&ack);
            if !delta.is_empty() {
                delta_sequence = delta_sequence.wrapping_add(1) & 0x0fff;
                let body = encode_records(&delta);
                let delta = udp::frame(udp::CMD_DELTA, parsed.magic, delta_sequence, &body);
                let _ = stream.write_all(&delta);
            }
            let _ = stream.flush();
        } else if parsed.command == udp::CMD_SET_RETRY {
            // The set was applied on its first frame; repeat the
            // acknowledgement only.
            let ack = udp::frame(udp::CMD_ACK, parsed.magic, parsed.sequence, &[]);
            let _ = stream.write_all(&ack);
            let _ = stream.flush();
        } else {
            debug!(
                "tcp control cmd {:#04x} seq {} from {peer}",
                parsed.command, parsed.sequence
            );
        }
        head.drain(..length);
    }
    if let Some(id) = session {
        if let Ok(mut registry) = control.lock() {
            registry.remove(id);
        }
    }
    debug!(
        "conn {peer} control closed after {frames} frame(s), {:.3}s",
        opened.elapsed().as_secs_f32()
    );
}

/// Tell the apply worker that a state fetch is waiting for the model lock.
///
/// The apply worker processes a set backlog in a tight loop.  A state fetch
/// must not wait behind that whole backlog: while this guard is held, the
/// worker finishes the set it is applying and then waits for the fetch.
struct FetchGate(Arc<AtomicUsize>);

impl FetchGate {
    fn enter(waiting: &Arc<AtomicUsize>) -> Self {
        waiting.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(waiting))
    }
}

impl Drop for FetchGate {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Answer one request and close the connection.
fn handle(
    mut stream: TcpStream,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    device: Arc<RwLock<Device>>,
    remote: Arc<Mutex<RemoteSessions>>,
    state_fetch_waiting: Arc<AtomicUsize>,
    barrier: Arc<ApplyBarrier>,
    control: Arc<Mutex<ControlRegistry>>,
    present: Arc<AtomicBool>,
    settings: Arc<Mutex<crate::tcs_settings::Settings>>,
) {
    let peer_addr = stream.peer_addr().ok();
    let peer = peer_addr
        .map(|addr| addr.to_string())
        .unwrap_or_else(|| "?".to_string());
    let peer_ip: IpAddr = peer_addr
        .map(|addr| addr.ip())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let opened = Instant::now();
    debug!("conn {peer} open");
    let mut head = Vec::with_capacity(128);
    let mut chunk = [0u8; 256];
    loop {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    if !read_more(&mut stream, &mut head, 4, &mut chunk) {
        debug!("conn {peer} idle after {:.3}s", opened.elapsed().as_secs_f32());
        return;
    }
    debug!(
        "conn {peer} first {:02x?}",
        &head[..head.len().min(8)]
    );
    if is_control_frame(&head) {
        if !present.load(Ordering::SeqCst) {
            return;
        }
        handle_control(
            &mut stream,
            &backend,
            &mut head,
            &peer,
            peer_ip,
            opened,
            &control,
            &remote,
        );
        // The client may follow the control frames with an HTTP state
        // request on the same connection.  Serve what remains; an empty
        // remainder continues to the next request on this connection.
        if head.is_empty() {
            continue;
        }
        if head.len() < 4 && !read_more(&mut stream, &mut head, 4, &mut chunk) {
            return;
        }
    }
    while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < MAX_HEAD {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
            Err(_) => return,
        }
    }
    let text = String::from_utf8_lossy(&head);
    let line = text.lines().next().unwrap_or_default();
    let Some(path) = request_path(line) else {
        warn!("unparsable request: {line:?}");
        return;
    };
    debug!("GET {path}");

    let body = if path.starts_with("?t=deviceList") {
        let device = match device.read() {
            Ok(device) => device,
            Err(_) => return,
        };
        if !present.load(Ordering::SeqCst) {
            let _ = stream.write_all(UNAVAILABLE);
            return;
        }
        device.list_body().into_bytes()
    } else if path.starts_with("totalmix/") {
        // The Remote client reads the state with ?t=all or ?t=all<id>.
        // The other query forms return an empty reply, as TM does.
        if wants_state(path) {
            // Hold the served-device lock across the state snapshot.  The
            // release and switch transitions take the write lock, so the
            // client cannot receive the new backend under the old name.
            let device = match device.read() {
                Ok(device) => device,
                Err(_) => return,
            };
            if !present.load(Ordering::SeqCst) {
                let _ = stream.write_all(UNAVAILABLE);
                return;
            }
            // The client keeps every device name it has seen.  Serve the
            // state only for the unit this server actually holds, so a stale
            // name cannot display the live unit's state under another title.
            if !state_request_matches(path, &device.name) {
                let _ =
                    stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-length: 0\r\n\r\n");
                return;
            }
            // User authentication (REMOTE-PROTOCOL-SPEC §3.2): with user
            // management on, the ?t=all suffix must be a valid user
            // token; an empty user list then accepts no Remote.  With
            // user management off, every fetch carries full rights.
            let rights = {
                let settings_guard = settings.lock().unwrap();
                if !settings_guard.remote_enabled() {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-length: 18\r\n\r\nError:UnknownUser\0",
                    );
                    return;
                }
                let users = settings_guard.users();
                if !settings_guard.user_management_enabled() {
                    crate::tcs_settings::Rights::Full
                } else {
                    let suffix = path.split("?t=all").nth(1).unwrap_or("");
                    let token: Option<u32> = suffix.parse().ok();
                    match token.and_then(|t| {
                        users
                            .iter()
                            .find(|u| crate::tcs_settings::remote_token(&u.name, u.passkey, device.id) == t)
                    }) {
                        Some(user) => user.rights.clone(),
                        None => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-length: 18\r\n\r\nError:UnknownUser\0",
                            );
                            return;
                        }
                    }
                }
            };
            // A full state pool returns an empty body, not an error.
            let has_room = match remote.lock() {
                Ok(remote) => remote.has_state_room(),
                Err(_) => return,
            };
            if !has_room {
                debug!("state session pool full for {peer}");
                Vec::new()
            } else {
                // A state fetch must include every set accepted before it.
                // Without the barrier the snapshot can omit an apply backlog;
                // the client then has to receive that backlog as deltas, and
                // a backlog larger than the change-log ring closes the
                // session as soon as it connects.
                barrier.wait();
                // Keep the apply worker out of the model while the snapshot
                // and the session cursor are taken together.
                let _fetch_gate = FetchGate::enter(&state_fetch_waiting);
                let allocation = match remote.lock() {
                    Ok(mut remote) => remote.allocate_state_rights(peer_ip, rights),
                    Err(_) => return,
                };
                match allocation {
                    None => {
                        debug!("state session pool full for {peer}");
                        Vec::new()
                    }
                    Some(allocation) => {
                        if !allocation.udp {
                            debug!("udp session entry pool full for {peer}");
                        }
                        debug!(
                            "state session {} for {peer} (udp entry {})",
                            allocation.id, allocation.udp
                        );
                        match backend.lock() {
                            Ok(backend) => backend.blob_with_session_id(allocation.id as u32),
                            Err(_) => return,
                        }
                    }
                }
            }
        } else {
            Vec::new()
        }
    } else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-length: 0\r\n\r\n");
        return;
    };
    let _ = stream.write_all(&response(&body));
    let _ = stream.flush();
    // Keep the HTTP/1.1 connection open.  The client fetches the device list
    // once a second and the state on connect; closing after one response
    // leaves a restarted client retrying instead of registering.
    let end = head
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
        .unwrap_or(head.len());
    head.drain(..end);
    debug!(
        "conn {peer} served after {:.3}s",
        opened.elapsed().as_secs_f32()
    );
    }
}

/// Serve HTTP requests until the process ends.
///
/// The served device is behind a lock because a unit switch replaces the
/// name and id under the live listener; the client's connection and session
/// stay.
pub fn serve(
    listener: TcpListener,
    backend: Arc<Mutex<Box<dyn Backend>>>,
    device: Arc<RwLock<Device>>,
    remote: Arc<Mutex<RemoteSessions>>,
    state_fetch_waiting: Arc<AtomicUsize>,
    barrier: Arc<ApplyBarrier>,
    control: Arc<Mutex<ControlRegistry>>,
    present: Arc<AtomicBool>,
    settings: Arc<Mutex<crate::tcs_settings::Settings>>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::SeqCst);
                    drop(stream);
                    continue;
                }
                let backend = Arc::clone(&backend);
                let device = Arc::clone(&device);
                let remote = Arc::clone(&remote);
                let state_fetch_waiting = Arc::clone(&state_fetch_waiting);
                let barrier = Arc::clone(&barrier);
                let control = Arc::clone(&control);
                let present = Arc::clone(&present);
                let settings = Arc::clone(&settings);
                let active = Arc::clone(&active);
                thread::spawn(move || {
                    struct Active(Arc<AtomicUsize>);
                    impl Drop for Active {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    let _active = Active(active);
                    handle(
                        stream,
                        backend,
                        device,
                        remote,
                        state_fetch_waiting,
                        barrier,
                        control,
                        present,
                        settings,
                    )
                });
            }
            Err(error) => warn!("accept failed: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_frame_is_not_http() {
        // The magic is the client's session nonce, not a fixed value.
        assert!(is_control_frame(&[0x01, 0x5a, 0x64, 0x7c]));
        assert!(is_control_frame(&[
            udp::CMD_SET,
            0x5a,
            0x02,
            0x00,
            1,
            0,
            0x10,
            0
        ]));
        assert!(!is_control_frame(b"GET "));
        assert!(!is_control_frame(&[0x00]));
    }

    #[test]
    fn the_path_drops_the_leading_slash() {
        assert_eq!(
            request_path("GET ?t=deviceList HTTP/1.1"),
            Some("?t=deviceList")
        );
        assert_eq!(
            request_path("GET /?t=deviceList HTTP/1.1"),
            Some("?t=deviceList")
        );
        assert_eq!(
            request_path("GET totalmix/Fireface-UCX-(1)?t=all HTTP/1.1"),
            Some("totalmix/Fireface-UCX-(1)?t=all")
        );
    }

    #[test]
    fn only_get_is_accepted() {
        assert_eq!(request_path("POST ?t=deviceList HTTP/1.1"), None);
    }

    #[test]
    fn only_t_all_returns_the_device_state() {
        assert!(wants_state("totalmix/Fireface-UC-(1)?t=all"));
        assert!(wants_state("totalmix/Fireface-UC-(1)?t=all123"));
        assert!(!wants_state("totalmix/Fireface-UC-(1)?level=2"));
        assert!(!wants_state("totalmix/Fireface-UC-(1)?new=2"));
        assert!(!wants_state("totalmix/Fireface-UC-(1)?set=2"));
        assert!(!wants_state("?t=deviceList"));
    }

    #[test]
    fn the_state_request_must_name_the_served_device() {
        assert!(state_request_matches(
            "totalmix/Fireface-UCX-(1)?t=all",
            "Fireface UCX (1)"
        ));
        assert!(state_request_matches(
            "totalmix/Fireface-UCX-(1)?t=all123",
            "Fireface UCX (1)"
        ));
        assert!(!state_request_matches(
            "totalmix/Fireface-UC-(1)?t=all",
            "Fireface UCX (1)"
        ));
        assert!(!state_request_matches(
            "totalmix/?t=all",
            "Fireface UCX (1)"
        ));
        assert!(!state_request_matches(
            "?t=deviceList",
            "Fireface UCX (1)"
        ));
    }

    #[test]
    fn the_list_is_a_two_element_array() {
        let device = Device {
            name: "Fireface UCX (1)".into(),
            id: 595_027_156,
        };
        assert_eq!(device.list_body(), "[\"Fireface UCX (1)\",595027156]");
    }

    #[test]
    fn a_quote_is_escaped() {
        let device = Device {
            name: "Fire\"face".into(),
            id: 1,
        };
        assert_eq!(device.list_body(), "[\"Fire\\\"face\",1]");
    }

    #[test]
    fn the_response_frames_the_body() {
        let out = response(b"abc");
        assert_eq!(
            out,
            b"HTTP/1.1 200 OK\r\nContent-length: 3\r\n\r\nabc".to_vec()
        );
    }

    #[test]
    fn a_waiting_server_refuses_to_advertise_a_device() {
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
            crate::backend::BlobBackend::empty(),
        )));
        let device = Arc::new(RwLock::new(Device {
            name: "Fireface UCX (1)".into(),
            id: 1,
        }));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let barrier = Arc::new(ApplyBarrier::new());
        let gate = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("listener address");
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect");
            stream
                .write_all(b"GET ?t=deviceList HTTP/1.1\r\n\r\n")
                .expect("request");
            let mut response = Vec::new();
            stream.read_to_end(&mut response).expect("response");
            response
        });
        let (stream, _) = listener.accept().expect("accept");
        handle(
            stream,
            backend,
            device,
            remote,
            gate,
            barrier,
            Arc::new(Mutex::new(ControlRegistry::new())),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(crate::tcs_settings::Settings::default())),
        );
        let response = client.join().unwrap();
        assert!(
            response.starts_with(b"HTTP/1.1 503"),
            "a waiting server advertised a device"
        );
        assert!(body_of(&response).is_empty());
    }

    fn body_of(response: &[u8]) -> &[u8] {
        let end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("end of response header")
            + 4;
        &response[end..]
    }

    #[test]
    fn a_fetch_during_an_apply_backlog_returns_a_consistent_state() {
        use crate::record::{f32_value, value_f32, SESSION_ID_KEY};
        use crate::remote_session::{ClientKey, CHANGE_LOG_MAX};
        use std::sync::mpsc::channel;

        // The accepted backlog holds more records than the change-log ring.
        // Without the barrier the state fetch returns a model snapshot taken
        // before this backlog is applied, and the new session then has to
        // receive it as deltas until its cursor falls behind the ring.
        let sets = 8u64;
        let records_per_set = CHANGE_LOG_MAX / sets as usize + 1;

        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
            crate::backend::BlobBackend::empty(),
        )));
        let device = Arc::new(RwLock::new(Device {
            name: "Fireface UCX (1)".into(),
            id: 1,
        }));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let barrier = Arc::new(ApplyBarrier::new());
        let gate = Arc::new(AtomicUsize::new(0));

        // The receive path accepted these sets before the fetch arrives.
        for _ in 0..sets {
            barrier.accept();
        }

        let (started_tx, started_rx) = channel();
        let worker_barrier = Arc::clone(&barrier);
        let worker_remote = Arc::clone(&remote);
        let worker_backend = Arc::clone(&backend);
        let worker = thread::spawn(move || {
            started_tx.send(()).unwrap();
            // Let the HTTP handler reach the barrier first.
            thread::sleep(Duration::from_millis(30));
            for set in 0..sets {
                let records: Vec<crate::record::Record> = (0..records_per_set)
                    .map(|index| {
                        let key = [
                            (index & 0xff) as u8,
                            ((index >> 8) & 0xff) as u8,
                            0,
                            0xb0,
                        ];
                        let value = (set * records_per_set as u64 + index as u64) as f32;
                        (key, f32_value(value))
                    })
                    .collect();
                let changed = worker_backend.lock().unwrap().apply(&records);
                worker_remote.lock().unwrap().record(&changed, None);
                worker_barrier.complete();
            }
        });
        started_rx.recv().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("listener address");
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect");
            stream
                .write_all(b"GET totalmix/Fireface-UCX-(1)?t=all HTTP/1.1\r\n\r\n")
                .expect("request");
            let mut response = Vec::new();
            stream.read_to_end(&mut response).expect("response");
            response
        });

        let (stream, _) = listener.accept().expect("accept");
        let mut fetch_settings = crate::tcs_settings::Settings::default();
        fetch_settings.set_user_management_enabled(false);
        handle(
            stream,
            backend,
            device,
            Arc::clone(&remote),
            gate,
            Arc::clone(&barrier),
            Arc::new(Mutex::new(ControlRegistry::new())),
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(fetch_settings)),
        );

        let response = client.join().unwrap();
        worker.join().unwrap();
        let body = body_of(&response);
        assert!(!body.is_empty(), "the fetch returned an empty body");

        let records = decode_records(body);
        let last_index = records_per_set - 1;
        let last_key = [
            (last_index & 0xff) as u8,
            ((last_index >> 8) & 0xff) as u8,
            0,
            0xb0,
        ];
        let last_value = (sets * records_per_set as u64 - 1) as f32;
        let served = records
            .iter()
            .find(|(key, _)| *key == last_key)
            .map(|(_, value)| value_f32(value));
        assert_eq!(
            served,
            Some(last_value),
            "the fetched state omits the applied backlog"
        );

        let session_id = records
            .iter()
            .find(|(key, _)| *key == SESSION_ID_KEY)
            .map(|(_, value)| value_f32(value) as u16)
            .expect("the fetch carries its session id");
        let key = ClientKey {
            ip: "127.0.0.1".parse().unwrap(),
            nonce: session_id,
        };
        let mut remote = remote.lock().unwrap();
        assert!(remote.contains(key), "the fetch allocated no UDP entry");
        assert_eq!(
            remote.take_changes(key),
            Ok(Vec::new()),
            "the client would receive the backlog a second time"
        );
    }

    #[test]
    fn a_persistent_connection_serves_a_second_request() {
        let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
            crate::backend::BlobBackend::empty(),
        )));
        let device = Arc::new(RwLock::new(Device {
            name: "Fireface UCX (1)".into(),
            id: 1,
        }));
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let barrier = Arc::new(ApplyBarrier::new());
        let gate = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("listener address");
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect");
            let mut bodies = Vec::new();
            for _ in 0..2 {
                stream
                    .write_all(b"GET ?t=deviceList HTTP/1.1\r\n\r\n")
                    .expect("request");
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).expect("header");
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head);
                let length: usize = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-length: "))
                    .expect("length")
                    .trim()
                    .parse()
                    .expect("length value");
                let mut body = vec![0u8; length];
                stream.read_exact(&mut body).expect("body");
                bodies.push(body);
            }
            bodies
        });
        let (stream, _) = listener.accept().expect("accept");
        handle(
            stream,
            backend,
            device,
            Arc::clone(&remote),
            gate,
            Arc::clone(&barrier),
            Arc::new(Mutex::new(ControlRegistry::new())),
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(crate::tcs_settings::Settings::default())),
        );
        let bodies = client.join().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0], bodies[1]);
        assert!(!bodies[0].is_empty());
    }

    #[test]
    fn remote_gate_laws() {
        fn fetch(settings: crate::tcs_settings::Settings) -> Vec<u8> {
            let backend: Arc<Mutex<Box<dyn Backend>>> = Arc::new(Mutex::new(Box::new(
                crate::backend::BlobBackend::empty(),
            )));
            let device = Arc::new(RwLock::new(Device {
                name: "Fireface UCX (1)".into(),
                id: 1,
            }));
            let remote = Arc::new(Mutex::new(RemoteSessions::new()));
            let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
            let address = listener.local_addr().expect("listener address");
            let client = thread::spawn(move || {
                let mut stream = TcpStream::connect(address).expect("connect");
                stream
                    .write_all(b"GET totalmix/Fireface-UCX-(1)?t=all HTTP/1.1\r\n\r\n")
                    .expect("request");
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).expect("header");
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head);
                let length: usize = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-length: "))
                    .expect("length")
                    .trim()
                    .parse()
                    .expect("length value");
                let mut body = vec![0u8; length];
                stream.read_exact(&mut body).expect("body");
                body
            });
            let (stream, _) = listener.accept().expect("accept");
            handle(
                stream,
                backend,
                device,
                remote,
                Arc::new(AtomicUsize::new(0)),
                Arc::new(ApplyBarrier::new()),
                Arc::new(Mutex::new(ControlRegistry::new())),
                Arc::new(AtomicBool::new(true)),
                Arc::new(Mutex::new(settings)),
            );
            client.join().unwrap()
        }

        let unknown = b"Error:UnknownUser\0".to_vec();
        // Management on with an empty user list accepts no Remote.
        assert_eq!(
            fetch(crate::tcs_settings::Settings::default()),
            unknown
        );
        // Management off accepts every fetch.
        let mut open = crate::tcs_settings::Settings::default();
        open.set_user_management_enabled(false);
        assert_ne!(fetch(open), unknown);
        // Server off refuses even with management off.
        let mut off = crate::tcs_settings::Settings::default();
        off.set_user_management_enabled(false);
        off.set_remote_enabled(false);
        assert_eq!(fetch(off), unknown);
    }

    #[test]
    fn closing_the_control_registry_sends_eleven() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("listener address");
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect");
            let mut frame = [0u8; 8];
            stream.read_exact(&mut frame).expect("close frame");
            frame
        });
        let (stream, _) = listener.accept().expect("accept");
        let mut registry = ControlRegistry::new();
        let magic = [0x5a, 0x12, 0x34];
        assert!(registry.register(&stream, magic).is_some());
        registry.close_all();
        let frame = client.join().unwrap();
        assert_eq!(frame[0], udp::CMD_SESSION_CLOSE);
        assert_eq!(frame[1..4], magic);
    }
}

