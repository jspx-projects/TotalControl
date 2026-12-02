//! The HTTP requests the Remote client makes.
//!
//! The client opens one connection per request, sends a request line and an
//! empty line, and reads the body by `Content-length`.  There is no `Host`
//! header and no other header.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, warn};

use crate::backend::Backend;
use crate::record::{decode_records, encode_records};
use crate::remote_session::RemoteSessions;
use crate::udp;

/// Bytes of request head the server will read before giving up.
const MAX_HEAD: usize = 4096;

/// The largest TCP control frame the server will read.
const MAX_CONTROL: usize = 65535;

/// How long the server waits for the rest of an HTTP request or control
/// frame.  A client that opens a connection and sends no request must not
/// hold the thread, and a controls write must not wait for an HTTP header.
const READ_TIMEOUT: Duration = Duration::from_millis(1000);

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
    opened: Instant,
) {
    let _ = stream.set_read_timeout(Some(CONTROL_TIMEOUT));
    let mut chunk = [0u8; 2048];
    let mut frames = 0u32;
    let mut delta_sequence = 0u16;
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
        frames = frames.wrapping_add(1);
        if parsed.command == udp::CMD_SET {
            let writes = decode_records(&head[udp::HEADER_LEN..length]);
            let delta = match backend.lock() {
                Ok(mut backend) => udp::apply_set(&mut **backend, &writes),
                Err(_) => Vec::new(),
            };
            debug!(
                "tcp set {} record(s), {} echoed",
                writes.len(),
                delta.len()
            );
            // Mirror the UDP channel: acknowledge the write, then echo the
            // session registration and the changed records.  A client that
            // waits for the registration echo drops the session otherwise.
            let ack = udp::frame(udp::CMD_ACK, parsed.magic, parsed.sequence, &[]);
            let _ = stream.write_all(&ack);
            if !delta.is_empty() {
                delta_sequence = delta_sequence.wrapping_add(1);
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
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let mut head = Vec::with_capacity(128);
    let mut chunk = [0u8; 256];
    if !read_more(&mut stream, &mut head, 4, &mut chunk) {
        debug!("conn {peer} closed before a request after {:.3}s", opened.elapsed().as_secs_f32());
        return;
    }
    debug!(
        "conn {peer} first {:02x?}",
        &head[..head.len().min(8)]
    );
    if is_control_frame(&head) {
        handle_control(&mut stream, &backend, &mut head, &peer, opened);
        // The client may follow the control frames with an HTTP state
        // request on the same connection.  Serve what remains; an empty
        // remainder just closes the control connection.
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
        match device.read() {
            Ok(device) => device.list_body().into_bytes(),
            Err(_) => return,
        }
    } else if path.starts_with("totalmix/") {
        // The Remote client reads the state with ?t=all or ?t=all<id>.
        // The other query forms return an empty reply, as TM does.
        if wants_state(path) {
            // The client keeps every device name it has seen.  Serve the
            // state only for the unit this server actually holds, so a stale
            // name cannot display the live unit's state under another title.
            let is_served = match device.read() {
                Ok(device) => state_request_matches(path, &device.name),
                Err(_) => return,
            };
            if !is_served {
                let _ =
                    stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-length: 0\r\n\r\n");
                return;
            }
            // A state fetch allocates one of the ten state sessions and,
            // when the table has room, the client's UDP session entry.  The
            // session id's low 16 bits are the UDP nonce.  A full state pool
            // returns an empty body, not an error.
            let allocation = match remote.lock() {
                Ok(mut remote) => remote.allocate_state(peer_ip),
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
                    let _fetch_gate = FetchGate::enter(&state_fetch_waiting);
                    match backend.lock() {
                        Ok(backend) => backend.blob_with_session_id(allocation.id as u32),
                        Err(_) => return,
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
    // The server closes the connection right after the response, as the
    // Remote server does; the client reads the body by Content-length.
    debug!(
        "conn {peer} done after {:.3}s",
        opened.elapsed().as_secs_f32()
    );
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
) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let backend = Arc::clone(&backend);
                let device = Arc::clone(&device);
                let remote = Arc::clone(&remote);
                let state_fetch_waiting = Arc::clone(&state_fetch_waiting);
                thread::spawn(move || {
                    handle(
                        stream,
                        backend,
                        device,
                        remote,
                        state_fetch_waiting,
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
}

