//! The Remote client side: drive a running TotalMix FX.
//!
//! TotalMix FX is the server.  This module opens the HTTP requests, binds the
//! host port, registers the UDP session and writes set frames.  The session
//! nonce is the low 16 bits of the state sequence number, little-endian,
//! after the fixed `5a` byte.  See `docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::record::{
    decode_records, encode_records, f32_value, value_f32, Key, Record, Value, SEQUENCE_KEY,
};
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
    sequence: u16,
}

/// A set is dropped when its sequence repeats the host's last set sequence.
/// Each attempt therefore carries a new sequence and waits for its `09`
/// acknowledgement before the value is confirmed from the deltas.
const SET_ACK_TIMEOUT: Duration = Duration::from_millis(500);
/// The device write and its delta follow the set; allow for load.
const SET_CONFIRM_TIMEOUT: Duration = Duration::from_millis(3000);
/// Bounded attempts per record set.
const SET_MAX_ATTEMPTS: u32 = 8;

/// Allocate a 12-bit sequence that is unique for the session.
fn next_sequence(counter: &AtomicU16) -> u16 {
    loop {
        let sequence = counter.fetch_add(1, Ordering::Relaxed) & 0x0fff;
        if sequence != 0 {
            return sequence;
        }
    }
}

/// Whether a delta value matches a written value.
fn value_matches(written: &Value, current: &Value) -> bool {
    if written == current {
        return true;
    }
    let written = value_f32(written);
    let current = value_f32(current);
    if !written.is_finite() || !current.is_finite() {
        return false;
    }
    let difference = (written - current).abs();
    if difference >= 0.01 {
        return false;
    }
    // A tolerance that is absolute alone would treat two different text
    // values as equal; require the values to agree relatively as well.
    let scale = written.abs().max(current.abs());
    scale == 0.0 || difference <= scale * 1e-5
}

/// The state shared between the client and its receive thread.
struct Shared {
    socket: Arc<UdpSocket>,
    magic: [u8; 3],
    target: String,
    live: Arc<Mutex<BTreeMap<Key, Value>>>,
    pending: Arc<Mutex<Option<PendingSet>>>,
    running: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    meters: Arc<Mutex<Option<Vec<u8>>>>,
    sequence: Arc<AtomicU16>,
    registration: Vec<u8>,
}

/// Run the session receive loop until the client drops or the server closes.
fn spawn_session(shared: Shared) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let Shared {
            socket,
            magic,
            target,
            live,
            pending,
            running,
            ready,
            closed,
            meters,
            sequence,
            registration,
        } = shared;
        let mut tick: u32 = 0;
        let mut last_delta: u16 = 0;
        let mut last_event = Instant::now();
        while running.load(Ordering::Relaxed) {
            // One heartbeat every third 10 ms tick, about 33 per second.
            if tick % 3 == 0 {
                let _ = socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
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
                let frame_sequence = u16::from_le_bytes([buf[4], buf[5]]);
                match buf[0] {
                    udp::CMD_DELTA | udp::CMD_DELTA_RETRY => {
                        ready.store(true, Ordering::Relaxed);
                        last_event = Instant::now();
                        if frame_sequence != last_delta {
                            last_delta = frame_sequence;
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
                            &udp::frame(udp::CMD_DELTA_ACK, magic, frame_sequence, &[]),
                            &target,
                        );
                    }
                    udp::CMD_ACK => {
                        last_event = Instant::now();
                        if let Ok(mut pending) = pending.lock() {
                            if pending
                                .as_ref()
                                .is_some_and(|set| set.sequence == frame_sequence)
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
            // A silent session re-registers after 2.5 s.  The repeat carries
            // a new sequence because the host drops a repeated set sequence.
            if last_event.elapsed() >= Duration::from_millis(2500) {
                let _ = socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                let _ = socket.send_to(
                    &udp::frame(udp::CMD_SET, magic, next_sequence(&sequence), &registration),
                    &target,
                );
                last_event = Instant::now();
            }
            tick = tick.wrapping_add(1);
            thread::sleep(Duration::from_millis(10));
        }
    })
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
    /// The 12-bit set sequence, shared with the receive thread so session
    /// re-registration also carries a new sequence.
    sequence: Arc<AtomicU16>,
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
        let sequence = Arc::new(AtomicU16::new(1));
        socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
        let registration = {
            let mut body = Vec::from(udp::SESSION_KEY);
            body.extend_from_slice(&f32_value(0.0));
            body
        };
        socket.send_to(
            &udp::frame(udp::CMD_SET, magic, next_sequence(&sequence), &registration),
            &target,
        )?;

        let live: Arc<Mutex<BTreeMap<Key, Value>>> =
            Arc::new(Mutex::new(state.iter().copied().collect()));
        let running = Arc::new(AtomicBool::new(true));
        let ready = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<Option<PendingSet>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let meters: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let thread = spawn_session(Shared {
            socket: Arc::clone(&socket),
            magic,
            target: target.clone(),
            live: Arc::clone(&live),
            pending: Arc::clone(&pending),
            running: Arc::clone(&running),
            ready: Arc::clone(&ready),
            closed: Arc::clone(&closed),
            meters: Arc::clone(&meters),
            sequence: Arc::clone(&sequence),
            registration: registration.clone(),
        });

        // The server starts applying set frames only after it has sent the
        // session's first state delta.  Re-send the registration until the
        // first delta arrives, then let the session settle before any write.
        // Every repeat carries a new sequence: the host drops a set whose
        // sequence equals its last set sequence.
        let deadline = Instant::now() + Duration::from_secs(5);
        while wait_for_session && !ready.load(Ordering::Relaxed) && Instant::now() < deadline {
            socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target)?;
            socket.send_to(
                &udp::frame(udp::CMD_SET, magic, next_sequence(&sequence), &registration),
                &target,
            )?;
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
            sequence,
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

    /// Write one or more records with one set frame and confirm them.
    ///
    /// Set frames travel on the UDP channel.  The TCP connection carries
    /// HTTP requests only.  The host drops a set whose sequence repeats its
    /// last set sequence, so every attempt carries a new 12-bit sequence.
    /// The set waits for the `09` acknowledgement, then for the `0b` delta
    /// that carries the changed record, and retries on a drop or an
    /// unconfirmed write.  A set to the value a record already holds needs
    /// no delta and is confirmed by the acknowledgement alone.
    pub fn set_records(&mut self, records: &[Record]) -> io::Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let target = format!("{}:{}", self.host, self.port);
        let body = encode_records(records);
        // A record whose value already equals the written value needs no
        // delta.  Every other record must differ from its pre-write value
        // once the write lands; the host may couple the final value, so the
        // check is that the record changed, not that it holds the raw write.
        let plan: Vec<(Key, Option<Value>)> = {
            let live = self
                .live
                .lock()
                .map_err(|_| io::Error::other("live state lock"))?;
            records
                .iter()
                .map(|(key, value)| match live.get(key) {
                    Some(old) if !value_matches(value, old) => (*key, Some(*old)),
                    Some(_) => (*key, None),
                    None => (*key, None),
                })
                .collect()
        };
        for _ in 0..SET_MAX_ATTEMPTS {
            let sequence = next_sequence(&self.sequence);
            if let Ok(mut pending) = self.pending.lock() {
                *pending = Some(PendingSet { sequence });
            }
            let frame = udp::frame(udp::CMD_SET, self.magic, sequence, &body);
            if let Err(error) = self.socket.send_to(&frame, &target) {
                if let Ok(mut pending) = self.pending.lock() {
                    *pending = None;
                }
                return Err(error);
            }
            if self.wait_for_ack(sequence) {
                if self.confirm(&plan) {
                    return Ok(());
                }
                // A lost delta leaves the live map stale, and the host sends
                // no second delta for a value it already holds.  Resync from
                // the full state before the next attempt.
                if self.refresh_live().is_ok() && self.confirm(&plan) {
                    return Ok(());
                }
            } else if self.is_confirmed(&plan) {
                return Ok(());
            }
        }
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "set was not acknowledged and confirmed",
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

    /// Whether every record that must change has changed.
    fn is_confirmed(&self, plan: &[(Key, Option<Value>)]) -> bool {
        match self.live.lock() {
            Ok(live) => plan.iter().all(|(key, old)| match old {
                Some(old) => live
                    .get(key)
                    .is_some_and(|current| !value_matches(old, current)),
                None => true,
            }),
            Err(_) => false,
        }
    }

    /// Wait for the deltas to change every record that must change.
    fn confirm(&self, plan: &[(Key, Option<Value>)]) -> bool {
        let deadline = Instant::now() + SET_CONFIRM_TIMEOUT;
        loop {
            if self.is_confirmed(plan) {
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

    /// Write one record with a set frame and confirm it.
    pub fn set(&mut self, key: Key, value: Value) -> io::Result<()> {
        self.set_records(&[(key, value)])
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
        let pending: Arc<Mutex<Option<PendingSet>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let meters: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let thread = spawn_session(Shared {
            socket: Arc::clone(&socket),
            magic,
            target: addr.to_string(),
            live: Arc::clone(&live),
            pending: Arc::clone(&pending),
            running: Arc::clone(&running),
            ready: Arc::clone(&ready),
            closed: Arc::clone(&closed),
            meters: Arc::clone(&meters),
            sequence: Arc::clone(&sequence),
            registration: Vec::new(),
        });
        Client {
            host: "127.0.0.1".to_string(),
            port: addr.port(),
            device: "test".to_string(),
            id: 0,
            state: Vec::new(),
            live,
            magic,
            socket,
            sequence,
            running,
            ready,
            pending,
            closed,
            meters,
            thread: Some(thread),
        }
    }

    #[test]
    fn a_set_is_retried_with_a_new_sequence_and_confirmed() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let server = FakeServer::start(2, true, None);
        let mut client = test_client(server.addr, vec![(key, f32_value(-12.0))]);
        client.set_f32(key, -6.0).expect("confirmed set");
        let sets = server.sets.lock().expect("set log");
        assert_eq!(sets.len(), 3, "two drops then one accepted set");
        let sequences: std::collections::BTreeSet<u16> =
            sets.iter().map(|(sequence, _)| *sequence).collect();
        assert_eq!(sequences.len(), 3, "every attempt has a new sequence");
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
        client.set_f32(key, -6.0).expect("acknowledged set");
        assert_eq!(server.sets.lock().expect("set log").len(), 1);
    }

    #[test]
    fn a_coupled_final_value_confirms_the_set() {
        let key = [0x00, 0x0a, 0x00, 0xc1];
        let server = FakeServer::start(0, true, Some(-20.0));
        let mut client = test_client(server.addr, vec![(key, f32_value(-12.0))]);
        client
            .set_f32(key, -6.0)
            .expect("the record changed even though the host coupled its value");
        assert_eq!(client.get(key).unwrap(), Some(-20.0));
    }
}
