//! OSC transport for TCS: one UDP socket, inbound packets forwarded
//! to the surface manager, outbound feedback packets drained from a
//! channel.  Dialects are codecs (`osc_rme`, `osc_global`); this
//! module only moves packets and keeps the debug log ring.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use rosc::{OscMessage, OscPacket, OscType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OscConfig {
    pub recv_port: u16,
    pub send_port: u16,
    pub send_host: IpAddr,
    pub dialect: OscDialect,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum OscDialect {
    #[default]
    Classic,
    Global,
}

/// Bounded debug log ring with a drain cursor for the link forwarder.
pub struct LogRing {
    lines: Mutex<VecDeque<String>>,
}

impl LogRing {
    pub fn new() -> LogRing {
        LogRing { lines: Mutex::new(VecDeque::new()) }
    }
    pub fn push(&self, line: String) {
        let mut lines = self.lines.lock().unwrap();
        while lines.len() >= 500 {
            lines.pop_front();
        }
        lines.push_back(line);
    }
    pub fn drain(&self) -> Vec<String> {
        self.lines.lock().unwrap().drain(..).collect()
    }
    pub fn clear(&self) {
        self.lines.lock().unwrap().clear();
    }
}

pub fn log_line(dir: &str, addr: &str, args: &[OscType]) -> String {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = elapsed.as_secs() % 86400;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    format!("{h:02}:{m:02}:{s:02}.{:03} {dir} {addr} {args:?}", elapsed.subsec_millis())
}

pub fn flatten(packet: OscPacket) -> Vec<OscMessage> {
    let mut messages = Vec::new();
    let mut pending = vec![packet];
    while let Some(packet) = pending.pop() {
        match packet {
            OscPacket::Message(msg) => messages.push(msg),
            OscPacket::Bundle(bundle) => pending.extend(bundle.content.into_iter().rev()),
        }
    }
    messages
}

pub struct OscHandle {
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    send_tx: mpsc::Sender<OscPacket>,
    pub log: Arc<LogRing>,
}

impl OscHandle {
    pub fn send(&self, packet: OscPacket) {
        if self.send_tx.send(packet).is_err() {
            self.alive.store(false, Ordering::Relaxed);
        }
    }
    /// Worker liveness: false once a transport thread has exited
    /// (receiver or sender failure, or a disconnected channel).
    /// The surface manager treats a dead worker like no worker and
    /// respawns it under the retry backoff.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Bind the OSC socket and spawn the receiver and sender threads.
/// Inbound messages arrive on `inbound` as flattened OSC messages.
pub fn spawn(
    config: OscConfig,
    inbound: mpsc::Sender<OscMessage>,
) -> Option<OscHandle> {
    let bind_ip = if config.send_host.is_loopback() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    };
    let recv_addr = SocketAddr::new(bind_ip, config.recv_port);
    let socket = match UdpSocket::bind(recv_addr) {
        Ok(s) => s,
        Err(err) => {
            log::error!("OSC: failed to bind {recv_addr}: {err}");
            return None;
        }
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
    let send_addr = SocketAddr::new(config.send_host, config.send_port);
    log::info!("OSC: listening on {recv_addr}, feedback to {send_addr}");
    let stop = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));
    let log = Arc::new(LogRing::new());
    let (send_tx, send_rx) = mpsc::channel::<OscPacket>();
    {
        let socket = socket.try_clone().ok()?;
        let stop = Arc::clone(&stop);
        let alive = Arc::clone(&alive);
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            let mut buf = [0u8; rosc::decoder::MTU];
            let mut recv_errors = 0u32;
            while !stop.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((size, _from)) => {
                        recv_errors = 0;
                        let Ok((_, packet)) = rosc::decoder::decode_udp(&buf[..size]) else {
                            continue;
                        };
                        for msg in flatten(packet) {
                            log.push(log_line("IN ", &msg.addr, &msg.args));
                            if inbound.send(msg).is_err() {
                                alive.store(false, Ordering::Relaxed);
                                return;
                            }
                        }
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut
                            || e.kind() == std::io::ErrorKind::Interrupted =>
                    {
                        continue;
                    }
                    Err(_) => {
                        recv_errors += 1;
                        if recv_errors >= 3 {
                            alive.store(false, Ordering::Relaxed);
                            return;
                        }
                    }
                }
            }
            alive.store(false, Ordering::Relaxed);
        });
    }
    {
        let stop = Arc::clone(&stop);
        let alive = Arc::clone(&alive);
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            let mut send_errors = 0u32;
            while !stop.load(Ordering::Relaxed) {
                match send_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(packet) => {
                        if let OscPacket::Message(ref msg) = packet {
                            log.push(log_line("OUT", &msg.addr, &msg.args));
                        }
                        if let Ok(bytes) = rosc::encoder::encode(&packet) {
                            match socket.send_to(&bytes, send_addr) {
                                Ok(_) => send_errors = 0,
                                Err(_) => {
                                    send_errors += 1;
                                    if send_errors >= 3 {
                                        alive.store(false, Ordering::Relaxed);
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        alive.store(false, Ordering::Relaxed);
                        return;
                    }
                }
            }
            alive.store(false, Ordering::Relaxed);
        });
    }
    Some(OscHandle { stop, alive, send_tx, log })
}
