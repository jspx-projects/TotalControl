//! The HTTP requests the Remote client makes.
//!
//! The client opens one connection per request, sends a request line and an
//! empty line, and reads the body by `Content-length`.  There is no `Host`
//! header and no other header.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use log::{debug, warn};

use crate::backend::Backend;

/// Bytes of request head the server will read before giving up.
const MAX_HEAD: usize = 4096;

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

/// Answer one request and close the connection.
fn handle(mut stream: TcpStream, backend: Arc<Mutex<Box<dyn Backend>>>, device: Device) {
    let peer = stream
        .peer_addr()
        .map(|addr| addr.to_string())
        .unwrap_or_else(|_| "?".to_string());
    let opened = std::time::Instant::now();
    debug!("conn {peer} open");
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut head = Vec::with_capacity(128);
    let mut chunk = [0u8; 256];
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
        device.list_body().into_bytes()
    } else if path.starts_with("totalmix/") {
        match backend.lock() {
            Ok(backend) => backend.blob(),
            Err(_) => return,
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
pub fn serve(listener: TcpListener, backend: Arc<Mutex<Box<dyn Backend>>>, device: Device) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let backend = Arc::clone(&backend);
                let device = device.clone();
                thread::spawn(move || handle(stream, backend, device));
            }
            Err(error) => warn!("accept failed: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
