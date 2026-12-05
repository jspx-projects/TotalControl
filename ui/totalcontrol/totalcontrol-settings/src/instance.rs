//! The settings application's single-instance socket.
//!
//! The tray launches the binary for every request.  The first process serves
//! the windows; a later launch sends its request to the first and exits.
//! One request per line: `show all`, `show <page>` or `hide`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use iced::futures::{stream::BoxStream, StreamExt};
use iced::Subscription;

use crate::app::Command;

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("totaldaemon-settings.sock")
}

type Channel = (
    UnboundedSender<Command>,
    Mutex<Option<UnboundedReceiver<Command>>>,
);

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

fn events() -> BoxStream<'static, Command> {
    match channel().1.lock().ok().and_then(|mut rx| rx.take()) {
        Some(rx) => rx.boxed(),
        None => iced::futures::stream::pending().boxed(),
    }
}

pub fn subscription() -> Subscription<Command> {
    Subscription::run(events)
}

/// Claim the session's settings instance.  `false` means another process
/// accepted the request and this launch exits.
pub fn claim(command: Command) -> bool {
    let path = socket_path();
    if send(&path, command) {
        return false;
    }
    match UnixListener::bind(&path) {
        Ok(listener) => {
            listen(listener);
            true
        }
        // A live instance may have bound the path between our first connect
        // and this bind.  A stale file after a crash reaches the retry below.
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            if send(&path, command) {
                return false;
            }
            let _ = std::fs::remove_file(&path);
            match UnixListener::bind(&path) {
                Ok(listener) => {
                    listen(listener);
                    true
                }
                // A read-only runtime directory: run without the
                // single-instance guarantee rather than not at all.
                Err(_) => true,
            }
        }
        Err(_) => true,
    }
}

fn send(path: &std::path::Path, command: Command) -> bool {
    match UnixStream::connect(path) {
        Ok(mut stream) => writeln!(stream, "{}", command.line()).is_ok(),
        Err(_) => false,
    }
}

fn listen(listener: UnixListener) {
    std::thread::Builder::new()
        .name("totaldaemon-settings-instance".into())
        .spawn(move || serve(listener))
        .ok();
}

fn serve(listener: UnixListener) {
    for stream in listener.incoming().flatten() {
        let mut line = String::new();
        if BufReader::new(stream).read_line(&mut line).is_ok() {
            if let Some(command) = Command::parse(line.trim()) {
                let _ = channel().0.unbounded_send(command);
            }
        }
    }
}

/// Remove the socket when the last window closes.  A stale file is also
/// removed by the next launch before it binds.
pub fn remove_socket() {
    let _ = std::fs::remove_file(socket_path());
}
