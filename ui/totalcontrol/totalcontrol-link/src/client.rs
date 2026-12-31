//! Link client session: handshake, then one reader thread forwards
//! snapshots, deltas, meter frames, Acks and events to the application.
//!
//! The session tracks the revision cursor.
//! Only Snapshot and Delta frames advance it (§4).
//! A delta whose base is ahead of the cursor is a gap:
//! the session emits `Gap` and requests a fresh snapshot.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use crate::frame::*;
use crate::payload::*;
use crate::record::Record;

#[derive(Debug)]
pub enum ClientEvent {
    Snapshot { epoch: u64, revision: u64, records: Vec<Record> },
    Delta { epoch: u64, base: u64, revision: u64, origin: u32, records: Vec<Record> },
    Meters(MeterFrame),
    Ack(Ack),
    ActionResult(crate::payload::ActionResult),
    SettingsResult(crate::payload::SettingsResult),
    DialogShow(crate::payload::DialogShow),
    DialogClosed(crate::payload::DialogClosedMsg),
    EngineStatus(serde_json::Value),
    Log { source: String, line: String },
    Event(Event),
    /// A delta arrived whose base revision is not the held cursor.
    /// A resync request was sent; a fresh snapshot follows.
    Gap { expected: u64, got_base: u64 },
    Closed(String),
}

enum ConnWriter {
    Unix(UnixStream),
    Tcp(std::net::TcpStream),
}

impl Write for ConnWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            ConnWriter::Unix(s) => s.write(buf),
            ConnWriter::Tcp(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            ConnWriter::Unix(s) => s.flush(),
            ConnWriter::Tcp(s) => s.flush(),
        }
    }
}

impl ConnWriter {
    fn shutdown_both(&mut self) {
        match self {
            ConnWriter::Unix(s) => {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            ConnWriter::Tcp(s) => {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

pub struct Session {
    writer: Arc<Mutex<ConnWriter>>,
    seq: Arc<AtomicU64>,
    pub events: mpsc::Receiver<ClientEvent>,
    /// The revision cursor: advanced by Acks and applied deltas.
    pub cursor: Arc<AtomicU64>,
    pub hello_ack: HelloAck,
}

impl Session {
    pub fn connect_unix(path: &Path, hello: Hello) -> Result<Session, String> {
        let stream = UnixStream::connect(path)
            .map_err(|e| format!("link connect {}: {e}", path.display()))?;
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        Session::handshake(reader, ConnWriter::Unix(stream), hello, None)
    }

    /// Connect over TCP.  With a token, answers the server challenge
    /// (CLIENT-SPEC §2): proof = HMAC-SHA256(sha256(token), nonce).
    pub fn connect_tcp(addr: &str, hello: Hello, token: Option<&str>) -> Result<Session, String> {
        let stream = std::net::TcpStream::connect(addr)
            .map_err(|e| format!("link connect {addr}: {e}"))?;
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        Session::handshake(reader, ConnWriter::Tcp(stream), hello, token)
    }

    fn handshake<R: Read + Send + 'static>(
        mut reader: R,
        mut writer: ConnWriter,
        hello: Hello,
        token: Option<&str>,
    ) -> Result<Session, String> {
        let payload =
            serde_json::to_vec(&hello).map_err(|e| format!("link hello: {e}"))?;
        write_frame(&mut writer, &Frame { kind: KIND_HELLO, flags: 0, seq: 0, payload })
            .map_err(|e| e.to_string())?;
        let mut frame = read_frame(&mut reader).map_err(|e| e.to_string())?;
        if frame.kind == KIND_AUTH_CHALLENGE {
            let Some(token) = token else {
                return Err("link: server requires authentication".into());
            };
            let challenge: crate::payload::AuthChallenge =
                serde_json::from_slice(&frame.payload).map_err(|e| e.to_string())?;
            let nonce = crate::payload::parse_hex(&challenge.nonce);
            let proof = crate::payload::auth_proof_for(token, &nonce);
            let payload = serde_json::to_vec(&crate::payload::AuthProof { proof })
                .map_err(|e| e.to_string())?;
            write_frame(&mut writer, &Frame { kind: KIND_AUTH_PROOF, flags: 0, seq: 0, payload })
                .map_err(|e| e.to_string())?;
            frame = read_frame(&mut reader).map_err(|e| e.to_string())?;
        }
        if frame.kind != KIND_HELLO_ACK {
            return Err(format!("link handshake: unexpected frame kind {}", frame.kind));
        }
        let ack: HelloAck = serde_json::from_slice(&frame.payload)
            .map_err(|e| format!("link handshake: bad HelloAck: {e}"))?;
        let resume_revision = ack.revision;
        let writer = Arc::new(Mutex::new(writer));
        let cursor = Arc::new(AtomicU64::new(resume_revision));
        let seq = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::sync_channel(1024);
        let reader_writer = Arc::clone(&writer);
        let reader_seq = Arc::clone(&seq);
        let reader_cursor = Arc::clone(&cursor);
        std::thread::spawn(move || {
            reader_loop(reader, tx, reader_writer, reader_seq, reader_cursor);
        });
        Ok(Session { writer, seq, events: rx, cursor, hello_ack: ack })
    }

    fn send(&self, kind: u16, payload: Vec<u8>) -> Result<(), String> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) as u32;
        let mut stream = self.writer.lock().unwrap();
        write_frame(&mut *stream, &Frame { kind, flags: 0, seq, payload })
            .map_err(|e| e.to_string())
    }

    /// Send one keepalive Ping. The server replies Pong at once.
    pub fn ping(&self) -> Result<(), String> {
        self.send(KIND_PING, Vec::new())
    }

    /// Request a fresh snapshot (gap recovery, explicit resync).
    pub fn request_resync(&self) -> Result<(), String> {
        self.send(KIND_RESYNC, Vec::new())
    }

    /// Send raw records as one Set (slice 2 writes; the server refuses
    /// them until the write path lands).
    pub fn send_set(&self, records: &[Record], request_id: u64) -> Result<(), String> {
        self.send_set_batch(records, request_id, 0, false)
    }

    /// Send one atomic batch: request id (the command id for
    /// deduplication), gesture id (0 = no gesture), the gesture-end
    /// flag, then the records.
    pub fn send_set_batch(
        &self,
        records: &[Record],
        request_id: u64,
        gesture_id: u64,
        gesture_end: bool,
    ) -> Result<(), String> {
        let mut payload = Vec::with_capacity(17 + records.len() * 8);
        payload.extend_from_slice(&request_id.to_le_bytes());
        payload.extend_from_slice(&gesture_id.to_le_bytes());
        payload.push(gesture_end as u8);
        payload.extend_from_slice(&crate::record::encode_records(records));
        self.send(KIND_SET_BATCH, payload)
    }

    /// Send one named action with its parameter object.
    pub fn send_action(
        &self,
        name: &str,
        params: serde_json::Value,
        request_id: u64,
    ) -> Result<(), String> {
        let request = crate::payload::ActionRequest {
            request_id,
            name: name.to_string(),
            params,
        };
        let payload =
            serde_json::to_vec(&request).map_err(|e| format!("link action: {e}"))?;
        self.send(KIND_ACTION, payload)
    }

    pub fn send_settings_get(&self, page: &str, request_id: u64) -> Result<(), String> {
        let req = crate::payload::SettingsRequest {
            request_id,
            op: "get".into(),
            page: page.to_string(),
            change: None,
        };
        self.send_json(KIND_SETTINGS, &req)
    }

    pub fn send_settings_set(
        &self,
        page: &str,
        change: serde_json::Value,
        request_id: u64,
    ) -> Result<(), String> {
        let req = crate::payload::SettingsRequest {
            request_id,
            op: "set".into(),
            page: page.to_string(),
            change: Some(change),
        };
        self.send_json(KIND_SETTINGS, &req)
    }

    pub fn send_dialog_accept(&self, id: u64) -> Result<(), String> {
        self.send_json(KIND_DIALOG_ACCEPT, &serde_json::json!({ "id": id }))
    }

    pub fn send_dialog_decline(&self, id: u64) -> Result<(), String> {
        self.send_json(KIND_DIALOG_DECLINE, &serde_json::json!({ "id": id }))
    }

    pub fn send_dialog_answer(&self, id: u64, choice: &str) -> Result<(), String> {
        self.send_json(
            KIND_DIALOG_ANSWER,
            &crate::payload::DialogAnswerMsg { id, choice: choice.to_string() },
        )
    }

    fn send_json<T: serde::Serialize>(&self, kind: u16, value: &T) -> Result<(), String> {
        let payload = serde_json::to_vec(value).map_err(|e| format!("link json: {e}"))?;
        self.send(kind, payload)
    }

    pub fn shutdown(&self) {
        self.writer.lock().unwrap().shutdown_both();
    }
}

fn log_deltas() -> bool {
    static LOG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LOG.get_or_init(|| std::env::var_os("TOTALCONTROL_LOG_DELTAS").is_some())
}

fn log_frame(kind: &str, base: u64, revision: u64, records: &[Record]) {
    if log_deltas() {
        let keys: Vec<String> = records
            .iter()
            .map(|(k, v)| format!("{:02x?}={}", k, crate::record::value_f32(v)))
            .collect();
        eprintln!(
            "link ts_ms={} {kind} base={base} rev={revision} n={} [{}]",
            unix_ms(),
            records.len(),
            keys.join(" ")
        );
    }
}

/// Unix time in milliseconds, for correlating the env-gated trace hooks
/// across processes when measuring end-to-end lag.
pub(crate) fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn reader_loop<R: Read>(
    mut stream: R,
    tx: mpsc::SyncSender<ClientEvent>,
    writer: Arc<Mutex<ConnWriter>>,
    seq: Arc<AtomicU64>,
    cursor: Arc<AtomicU64>,
) {
    let mut snapshot_records: Vec<Record> = Vec::new();
    loop {
        let frame = match read_frame(&mut stream) {
            Ok(f) => f,
            Err(FrameError::Closed) => {
                let _ = tx.send(ClientEvent::Closed("link closed".into()));
                return;
            }
            Err(e) => {
                let _ = tx.send(ClientEvent::Closed(e.to_string()));
                return;
            }
        };
        match frame.kind {
            KIND_SNAPSHOT => {
                let Some((epoch, revision, records)) = decode_snapshot_chunk(&frame.payload)
                else {
                    continue;
                };
                snapshot_records.extend(records);
                if frame.flags & FLAG_MORE == 0 {
                    let all = std::mem::take(&mut snapshot_records);
                    log_frame("snapshot", 0, revision, &all);
                    cursor.store(revision, Ordering::Release);
                    if tx.send(ClientEvent::Snapshot { epoch, revision, records: all }).is_err() {
                        return;
                    }
                }
            }
            KIND_DELTA => {
                let Some((epoch, base, revision, origin, records)) =
                    decode_delta(&frame.payload)
                else {
                    continue;
                };
                let held = cursor.load(Ordering::Acquire);
                // Records are absolute values. A base at or behind the
                // cursor applies in stream order and converges.
                // Only a base ahead of the cursor is a gap.
                if base > held {
                    let _ = tx.send(ClientEvent::Gap { expected: held, got_base: base });
                    let s = seq.fetch_add(1, Ordering::Relaxed) as u32;
                    if let Ok(mut w) = writer.lock() {
                        let _ = write_frame(
                            &mut *w,
                            &Frame { kind: KIND_RESYNC, flags: 0, seq: s, payload: Vec::new() },
                        );
                    }
                    continue;
                }
                if revision > held {
                    cursor.store(revision, Ordering::Release);
                }
                log_frame("delta", base, revision, &records);
                if tx
                    .send(ClientEvent::Delta { epoch, base, revision, origin, records })
                    .is_err()
                {
                    return;
                }
            }
            KIND_METERS => {
                if let Some(meters) = MeterFrame::decode(&frame.payload) {
                    // Meters are latest-only. Drop when the app drains
                    // slowly instead of growing the queue without bound.
                    let _ = tx.try_send(ClientEvent::Meters(meters));
                }
            }
            KIND_ACK => {
                // An Ack correlates one request with one outcome.
                // It never advances the cursor.
                if let Ok(ack) = serde_json::from_slice::<Ack>(&frame.payload) {
                    if tx.send(ClientEvent::Ack(ack)).is_err() {
                        return;
                    }
                }
            }
            KIND_ACTION_RESULT => {
                if let Ok(result) = serde_json::from_slice::<crate::payload::ActionResult>(&frame.payload) {
                    if tx.send(ClientEvent::ActionResult(result)).is_err() {
                        return;
                    }
                }
            }
            KIND_SETTINGS_RESULT => {
                if let Ok(result) = serde_json::from_slice::<crate::payload::SettingsResult>(&frame.payload) {
                    if tx.send(ClientEvent::SettingsResult(result)).is_err() { return; }
                }
            }
            KIND_DIALOG_SHOW => {
                if let Ok(show) = serde_json::from_slice::<crate::payload::DialogShow>(&frame.payload) {
                    if tx.send(ClientEvent::DialogShow(show)).is_err() { return; }
                }
            }
            KIND_DIALOG_CLOSED => {
                if let Ok(closed) = serde_json::from_slice::<crate::payload::DialogClosedMsg>(&frame.payload) {
                    if tx.send(ClientEvent::DialogClosed(closed)).is_err() { return; }
                }
            }
            KIND_ENGINE_STATUS => {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&frame.payload) {
                    if tx.send(ClientEvent::EngineStatus(value)).is_err() { return; }
                }
            }
            KIND_LOG => {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&frame.payload) {
                    let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let line = v.get("line").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    if tx.send(ClientEvent::Log { source, line }).is_err() { return; }
                }
            }
            KIND_EVENT => {
                if let Ok(event) = serde_json::from_slice::<Event>(&frame.payload) {
                    if tx.send(ClientEvent::Event(event)).is_err() {
                        return;
                    }
                }
            }
            KIND_PING => {
                let s = seq.fetch_add(1, Ordering::Relaxed) as u32;
                if let Ok(mut w) = writer.lock() {
                    let _ = write_frame(
                        &mut *w,
                        &Frame { kind: KIND_PONG, flags: 0, seq: s, payload: frame.payload },
                    );
                }
            }
            _ => {}
        }
    }
}
