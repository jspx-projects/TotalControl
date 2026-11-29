//! The Remote client side: drive a running TotalMix FX.
//!
//! TotalMix FX is the server.  This module opens the HTTP requests, binds the
//! host port, registers the UDP session and writes set frames.  The session
//! nonce is the low 16 bits of the state sequence number, little-endian,
//! after the fixed `5a` byte.  See `docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`.

use std::io::{self, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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

/// The device name and id from `?t=deviceList`.
fn device_list(host: &str, port: u16) -> io::Result<(String, u64)> {
    let body = request(host, port, "/?t=deviceList")?;
    let value: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let list = value
        .as_array()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device list is not an array"))?;
    let name = list
        .first()
        .and_then(|value| value.as_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device name missing"))?;
    let id = list
        .get(1)
        .and_then(|value| value.as_u64())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "device id missing"))?;
    Ok((name.to_string(), id))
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

/// A live Remote client session.
pub struct Client {
    host: String,
    port: u16,
    pub device: String,
    pub id: u64,
    state: Vec<Record>,
    magic: [u8; 3],
    socket: Arc<UdpSocket>,
    sequence: u16,
    running: Arc<AtomicBool>,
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
        let (name, id) = device_list(host, port)?;
        if let Some(wanted) = device {
            if wanted != name {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("device {wanted} not offered; server has {name}"),
                ));
            }
        }
        let state = decode_records(&request(host, port, &device_path(&name))?);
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

        let running = Arc::new(AtomicBool::new(true));
        let thread = {
            let socket = Arc::clone(&socket);
            let running = Arc::clone(&running);
            let target = target.clone();
            thread::spawn(move || {
                while running.load(Ordering::Relaxed) {
                    let _ = socket.send_to(&udp::frame(udp::CMD_HEARTBEAT, magic, 0, &[]), &target);
                    let mut buf = [0u8; 2048];
                    while let Ok((len, _)) = socket.recv_from(&mut buf) {
                        if len >= udp::HEADER_LEN && buf[0] == udp::CMD_DELTA {
                            let delta = u16::from_le_bytes([buf[4], buf[5]]);
                            let _ = socket.send_to(
                                &udp::frame(udp::CMD_DELTA_ACK, magic, delta, &[]),
                                &target,
                            );
                        }
                    }
                    thread::sleep(Duration::from_millis(30));
                }
            })
        };

        Ok(Self {
            host: host.to_string(),
            port,
            device: name,
            id,
            state,
            magic,
            socket,
            sequence: 2,
            running,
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

    /// Fetch the current state from the server.
    pub fn fetch_state(&self) -> io::Result<Vec<Record>> {
        Ok(decode_records(&request(
            &self.host,
            self.port,
            &device_path(&self.device),
        )?))
    }

    /// Fetch the state and return one key's value.
    pub fn get(&self, key: Key) -> io::Result<Option<f32>> {
        Ok(self
            .fetch_state()?
            .into_iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, value)| value_f32(&value)))
    }

    /// Write one record with a set frame.
    pub fn set(&mut self, key: Key, value: Value) -> io::Result<()> {
        let mut body = Vec::with_capacity(8);
        body.extend_from_slice(&key);
        body.extend_from_slice(&value);
        let frame = udp::frame(udp::CMD_SET, self.magic, self.sequence, &body);
        self.sequence = self.sequence.wrapping_add(1);
        self.socket
            .send_to(&frame, format!("{}:{}", self.host, self.port))?;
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

    /// Write a state blob to a file.
    pub fn dump_state(&self, path: &std::path::Path) -> io::Result<()> {
        let state = self.fetch_state()?;
        let mut out = Vec::with_capacity(state.len() * 8);
        for (key, value) in state {
            out.extend_from_slice(&key);
            out.extend_from_slice(&value);
        }
        std::fs::write(path, out)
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
