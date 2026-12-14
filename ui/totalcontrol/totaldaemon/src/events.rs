//! One event channel between the tray icon, the popup and the daemon work.
//!
//! The StatusNotifierItem runs on its own thread.  It never changes the
//! daemon itself: a menu entry or a click sends an event here, the popup
//! applies it, and the popup publishes the resulting snapshot back to the
//! menu.  The watcher and the blocking start/stop/switch work report through
//! the same channel.

use std::sync::{Mutex, OnceLock};

use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use iced::futures::{stream::BoxStream, StreamExt};
use iced::Subscription;

use crate::daemon::RunState;
use crate::tray::Snapshot;

#[derive(Debug, Clone)]
pub enum Event {
    /// The icon was clicked.  The coordinates place the popup on X11.
    Toggle { x: i32, y: i32 },
    /// A second launch asked the first instance to show the popup.
    Show,
    /// Show or hide the inline action list in the popup.
    ToggleMenu,
    /// Re-read the devices and the daemon.
    Refresh,
    /// A fresh view of the machine.
    Snapshot(Snapshot),
    /// Serve a unit.  The popup switches the running server to it.
    Choose { model: String, serial: String },
    /// A blocking server operation finished.
    Finished(RunState),
    /// A startup-mismatch answer was refused.
    MismatchFailed(String),
    /// Open the settings application, optionally on one page.
    OpenSettings(Option<String>),
    /// Close the settings windows when they are open, otherwise open them.
    ToggleSettings,
    OpenMixer,
    /// Set the mixer GUI's visibility from the tray checkbox: checked
    /// launches or shows it, unchecked hides (closes) it.
    SetMixerVisible(bool),
    /// Show the About dialog, opening the popup when it is hidden.
    About,
    TogglePin,
    ToggleAutostart,
    Quit,
}

type Channel = (
    UnboundedSender<Event>,
    Mutex<Option<UnboundedReceiver<Event>>>,
);

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

pub fn send(event: Event) {
    let _ = channel().0.unbounded_send(event);
}

fn events() -> BoxStream<'static, Event> {
    match channel().1.lock().ok().and_then(|mut rx| rx.take()) {
        Some(rx) => rx.boxed(),
        None => iced::futures::stream::pending().boxed(),
    }
}

pub fn subscription() -> Subscription<Event> {
    Subscription::run(events)
}
