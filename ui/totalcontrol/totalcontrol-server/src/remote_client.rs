//! The Remote client side: drive a running TotalMix FX.
//!
//! TotalMix FX is the server.  This module opens the HTTP requests, binds the
//! host port, registers the UDP session and writes set frames.  The session
//! nonce is the low 16 bits of the state sequence number, little-endian,
//! after the fixed `5a` byte.  See `docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::record::{decode_records, f32_value, value_f32, Key, Record, Value, SEQUENCE_KEY};
use crate::udp;

/// One HTTP request to the Remote server.
fn request(host: &str, port: u16, path: &str) -> io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect((host, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(stream, "GET {path} HTTP/1.1\r\n\r\n")?;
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

/// The device names and ids from `?t=deviceList`.
fn device_list(host: &str, port: u16) -> io::Result<Vec<(String, u64)>> {
    let body = request(host, port, "/?t=deviceList")?;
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

/// The UDP session nonce: the low 16 bits of the state sequence.
pub fn nonce(state: &[Record]) -> io::Result<[u8; 3]> {
    let sequence = state
        .iter()
        .find(|(key, _)| *key == SEQUENCE_KEY)
        .map(|(_, value)| value_f32(value))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no sequence record"))?;
    let low = sequence as u32 as u16;
    let [lo, hi] = low.to_le_bytes();
    Ok([0x5a, lo, hi])
}

/// Fetch a device state, retrying while the server returns an empty body.
fn fetch_state(host: &str, port: u16, name: &str) -> io::Result<Vec<Record>> {
    let path = device_path(name);
    for _ in 0..12 {
        let body = request(host, port, &path)?;
        if !body.is_empty() {
            let state = decode_records(&body);
            if state.iter().any(|(key, _)| *key == SEQUENCE_KEY) {
                return Ok(state);
            }
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "state has no sequence record",
    ))
}

/// A set frame waiting for its `0x09` acknowledgement.
struct PendingSet {
    frame: Vec<u8>,
    sequence: u16,
    retries: u16,
    sent_at: Instant,
}

/// A live Remote client session.
pub struct Client {
    host: String,
    port: u16,
    pub device: String,
    pub id: u64,
    state: Vec<Record>,
    /// The live state: the fetched blob plus every accepted delta.
    live: Arc<Mutex<BTreeMap<Key, Value>>>,
    magic: [u8; 3],
    socket: Arc<UdpSocket>,
    sequence: u16,
    running: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    /// The set frame that has not been acknowledged yet.
    pending: Arc<Mutex<Option<PendingSet>>>,
    /// The server closed the session with `0x11`.
    closed: Arc<AtomicBool>,
    /// The last meter frame body, for protocol inspection.
    meters: Arc<Mutex<Option<Vec<u8>>>>,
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
        let devices = device_list(host, port)?;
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
        let state = fetch_state(host, port, &name)?;
        let magic = nonce(&state)?;

        let socket = UdpSocket::bind(("0.0.0.0", host_port))?;
        socket.set_nonblocking(true)?;
        let target = format!("{host}:{port}");
        let socket = Arc::new(socket);
        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
        let body = {
            let mut body = Vec::from(udp::SESSION_KEY);
            body.extend_from_slice(&f32_value(0.0));
            body
        };
        socket.send_to(&udp::frame(udp::CMD_SET, magic, 1, &body), &target)?;

        let live: Arc<Mutex<BTreeMap<Key, Value>>> =
            Arc::new(Mutex::new(state.iter().copied().collect()));
        let running = Arc::new(AtomicBool::new(true));
        let ready = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<Option<PendingSet>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let meters: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let registration = body.clone();
        let thread = {
            let socket = Arc::clone(&socket);
            let running = Arc::clone(&running);
            let ready = Arc::clone(&ready);
            let live = Arc::clone(&live);
            let pending = Arc::clone(&pending);
            let closed = Arc::clone(&closed);
            let meters = Arc::clone(&meters);
            let target = target.clone();
            thread::spawn(move || {
                let mut tick: u32 = 0;
                let mut last_delta: u16 = 0;
                let mut last_event = Instant::now();
                while running.load(Ordering::Relaxed) {
                    // One heartbeat every third 10 ms tick, about 33 per second.
                    if tick % 3 == 0 {
                        let _ =
                            socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                    }
                    let mut buf = [0u8; 2048];
                    while let Ok((len, _)) = socket.recv_from(&mut buf) {
                        if len < udp::HEADER_LEN {
                            continue;
                        }
                        let length = u16::from_le_bytes([buf[6], buf[7]]) as usize;
                        if length < udp::HEADER_LEN || length > len {
                            continue;
                        }
                        let sequence = u16::from_le_bytes([buf[4], buf[5]]);
                        match buf[0] {
                            udp::CMD_DELTA | udp::CMD_DELTA_RETRY => {
                                ready.store(true, Ordering::Relaxed);
                                last_event = Instant::now();
                                if sequence != last_delta {
                                    last_delta = sequence;
                                    if let Ok(mut state) = live.lock() {
                                        for record in buf[udp::HEADER_LEN..length].chunks_exact(8) {
                                            let mut key = [0u8; 4];
                                            let mut value = [0u8; 4];
                                            key.copy_from_slice(&record[..4]);
                                            value.copy_from_slice(&record[4..8]);
                                            state.insert(key, value);
                                        }
                                    }
                                }
                                let _ = socket.send_to(
                                    &udp::frame(udp::CMD_DELTA_ACK, magic, sequence, &[]),
                                    &target,
                                );
                            }
                            udp::CMD_ACK => {
                                last_event = Instant::now();
                                if let Ok(mut pending) = pending.lock() {
                                    if pending.as_ref().is_some_and(|set| set.sequence == sequence)
                                    {
                                        *pending = None;
                                    }
                                }
                            }
                            udp::CMD_SESSION_CLOSE => {
                                closed.store(true, Ordering::Relaxed);
                                running.store(false, Ordering::Relaxed);
                                break;
                            }
                            udp::CMD_METERS => {
                                if let Ok(mut meters) = meters.lock() {
                                    *meters = Some(buf[udp::HEADER_LEN..length].to_vec());
                                }
                            }
                            _ => {}
                        }
                    }
                    // Retry an unacknowledged set after five ticks, at most
                    // fifteen times.
                    if let Ok(mut pending) = pending.lock() {
                        if let Some(set) = pending.as_mut() {
                            if set.sent_at.elapsed() >= Duration::from_millis(50) {
                                if set.retries < 15 {
                                    set.retries += 1;
                                    set.sent_at = Instant::now();
                                    let _ = socket.send_to(&set.frame, &target);
                                } else {
                                    *pending = None;
                                }
                            }
                        }
                    }
                    // A silent session re-registers after 2.5 s.
                    if last_event.elapsed() >= Duration::from_millis(2500) {
                        let _ =
                            socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                        let _ = socket
                            .send_to(&udp::frame(udp::CMD_SET, magic, 1, &registration), &target);
                        last_event = Instant::now();
                    }
                    tick = tick.wrapping_add(1);
                    thread::sleep(Duration::from_millis(10));
                }
            })
        };

        // The server starts applying set frames only after it has sent the
        // session's first state delta.  Re-send the registration until the
        // first delta arrives, then let the session settle before any write.
        let deadline = Instant::now() + Duration::from_secs(5);
        while wait_for_session && !ready.load(Ordering::Relaxed) && Instant::now() < deadline {
            socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
            socket.send_to(&udp::frame(udp::CMD_SET, magic, 1, &body), &target)?;
            thread::sleep(Duration::from_millis(50));
        }
        if wait_for_session && !ready.load(Ordering::Relaxed) {
            running.store(false, Ordering::Relaxed);
            let _ = thread.join();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "session did not deliver its first state delta",
            ));
        }
        thread::sleep(Duration::from_millis(120));

        Ok(Self {
            host: host.to_string(),
            port,
            device: name,
            id,
            state,
            live,
            magic,
            socket,
            sequence: 2,
            running,
            ready,
            pending,
            closed,
            meters,
            thread: Some(thread),
        })
    }

    /// The state the session started from.
    pub fn state(&self) -> &[Record] {
        &self.state
    }

    /// The session nonce, for diagnostics.
    pub fn nonce(&self) -> [u8; 3] {
        self.magic
    }

    /// Whether the server closed the session with `0x11`.
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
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
    /// This is used for the initial snapshot and for diagnostics.  The live
    /// client follows the UDP deltas rather than polling this endpoint.
    pub fn fetch_state(&self) -> io::Result<Vec<Record>> {
        let path = device_path(&self.device);
        for _ in 0..8 {
            let body = request(&self.host, self.port, &path)?;
            if !body.is_empty() {
                let state = decode_records(&body);
                if state.iter().any(|(key, _)| *key == SEQUENCE_KEY) {
                    return Ok(state);
                }
            }
            thread::sleep(Duration::from_millis(120));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "state has no sequence record",
        ))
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

    /// Write one record with a set frame.
    ///
    /// Set frames travel on the UDP channel.  The TCP connection carries
    /// HTTP requests only.  The frame is kept until a `09` acknowledgement
    /// with the same sequence arrives; the session retransmits it as `07`.
    pub fn set(&mut self, key: Key, value: Value) -> io::Result<()> {
        let mut body = Vec::with_capacity(8);
        body.extend_from_slice(&key);
        body.extend_from_slice(&value);
        let sequence = self.sequence & 0x0fff;
        let frame = udp::frame(udp::CMD_SET, self.magic, sequence, &body);
        self.sequence = (sequence + 1) & 0x0fff;
        self.socket
            .send_to(&frame, format!("{}:{}", self.host, self.port))?;
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(PendingSet {
                frame,
                sequence,
                retries: 0,
                sent_at: Instant::now(),
            });
        }
        Ok(())
    }

    /// Write a binary32 value.
    pub fn set_f32(&mut self, key: Key, value: f32) -> io::Result<()> {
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
            self.set_f32(step.key, step.value)?;
            let confirmed = self.wait_for(step.key, step.value, Duration::from_millis(2500))?;
            if !hold.is_zero() {
                thread::sleep(hold);
            }
            // Restore even when the write was not confirmed.
            self.set_f32(step.key, old)?;
            let restored = self.wait_for(step.key, old, Duration::from_millis(2500))?;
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
    fn the_nonce_is_the_state_sequence() {
        let state = vec![(SEQUENCE_KEY, f32_value(10124.0))];
        assert_eq!(nonce(&state).unwrap(), [0x5a, 0x8c, 0x27]);
        let state = vec![(SEQUENCE_KEY, f32_value(10126.0))];
        assert_eq!(nonce(&state).unwrap(), [0x5a, 0x8e, 0x27]);
    }

    #[test]
    fn a_missing_sequence_is_an_error() {
        assert!(nonce(&[]).is_err());
    }
}
