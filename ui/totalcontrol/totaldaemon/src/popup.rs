//! The tray popup: daemon state, device selection, Remote status and the
//! launchers.
//!
//! The popup is a normal iced window opened from the tray process.  It is
//! placed from the `Activate` icon coordinates.  Positioning a window is an
//! X11 operation, so the event loop is created on XWayland when the session
//! offers it: the compositor then keeps the popup against the tray icon.  A
//! Wayland-only session places the window itself.
//!
//! The popup owns the daemon state.  The icon's menu and the watcher send
//! events; every blocking start, switch or stop runs on its own thread and
//! reports back through the same channel.  The popup publishes each resulting
//! snapshot to the icon, so both surfaces agree.

use std::ffi::OsString;
use std::sync::OnceLock;
use std::time::Duration;

use iced::keyboard;
use iced::widget::{
    button, checkbox, column, container, mouse_area, opaque, radio, row, scrollable, stack, text,
    tooltip, Space,
};
use iced::window;
use iced::{
    Alignment, Background, Border, Color, Element, Length, Point, Size, Subscription, Task, Theme,
};

use crate::daemon::{self, RunState, Selection, Unit};
use crate::events::{self, Event};
use crate::icons::{self, Glyph};
use crate::launcher;
use crate::tray::{self, Snapshot};

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 600.0;
const ICON: f32 = 20.0;

/// Where the source and the releases live.  The About dialog links here.
const REPO_URL: &str = "https://github.com/jspx-projects/TotalControl";

const BG: Color = Color::from_rgb(0.086, 0.094, 0.110);
const CARD: Color = Color::from_rgb(0.129, 0.141, 0.169);
const BORDER: Color = Color::from_rgb(0.239, 0.251, 0.286);
const TEXT: Color = Color::from_rgb(0.871, 0.882, 0.902);
const TEXT_SEC: Color = Color::from_rgb(0.565, 0.588, 0.635);
const GREEN: Color = Color::from_rgb(0.239, 0.839, 0.553);
const RED: Color = Color::from_rgb(0.902, 0.353, 0.353);
const AMBER: Color = Color::from_rgb(0.949, 0.643, 0.286);

pub struct Model {
    units: Vec<Unit>,
    selection: Selection,
    state: RunState,
    pinned: bool,
    /// A StatusNotifier host answered at startup. Without one the popup
    /// window replaces the tray icon and stays pinned and reopening.
    tray_host: bool,
    menu_open: bool,
    about_open: bool,
    mixer_running: bool,
    autostart: bool,
    window: Option<window::Id>,
    focused: bool,
    pending_position: Option<Point>,
    mismatch_error: Option<String>,
    published: Snapshot,
}

#[derive(Debug, Clone)]
pub enum Message {
    Event(Event),
    Focused(window::Id),
    Closed(window::Id),
    Unfocused(window::Id),
    Escape,
    CloseMenu,
    CloseAbout,
    CopyEndpoint(String),
    Copy(String),
    MismatchChoice(&'static str),
    /// Open the repository page in the session browser.
    OpenRepoUrl,
    Noop,
}

/// Run the popup daemon.  With a tray host it opens no window until the
/// tray asks for one. Without one it starts pinned: the popup window is
/// the tray's only visible surface, so it must never close itself away.
pub fn run(snapshot: Snapshot, tray_active: bool) -> iced::Result {
    force_x11_positioning();
    iced::daemon(
        move || {
            // The event loop has been created; child processes get the
            // session backends again.
            restore_session_backend();
            (Model::new(snapshot.clone(), tray_active), Task::none())
        },
        update,
        view,
    )
    .title(|_: &Model, _| "TotalControl".into())
    .theme(|_: &Model, _| Theme::Dark)
    .antialiasing(false)
    .subscription(subscription)
    .run()
}

/// The session's backend variables, kept while the event loop is created.
static SESSION_BACKEND: OnceLock<SessionBackend> = OnceLock::new();

struct SessionBackend {
    wayland_display: Option<OsString>,
    wayland_socket: Option<OsString>,
}

/// winit picks Wayland whenever `WAYLAND_DISPLAY` is set and offers no
/// runtime switch, so the variables are removed for event-loop creation and
/// restored by the first boot.  XWayland honours the icon coordinates; a
/// Wayland-only session keeps the native backend.
fn force_x11_positioning() {
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
    if !has_x11 {
        return;
    }
    let wayland_display = std::env::var_os("WAYLAND_DISPLAY");
    let wayland_socket = std::env::var_os("WAYLAND_SOCKET");
    if wayland_display.is_none() && wayland_socket.is_none() {
        return;
    }
    let _ = SESSION_BACKEND.set(SessionBackend {
        wayland_display,
        wayland_socket,
    });
    std::env::remove_var("WAYLAND_DISPLAY");
    std::env::remove_var("WAYLAND_SOCKET");
    // XWayland exposes the compositor's logical coordinate space.  Without
    // this, winit scales the requested position a second time and the window
    // lands off-screen.  Winit reads it when the first window is created, so
    // it stays set for the process lifetime.
    std::env::set_var("WINIT_X11_SCALE_FACTOR", "1");
}

/// Give the settings app and the mixer the session backends again.
fn restore_session_backend() {
    if let Some(backend) = SESSION_BACKEND.get() {
        if let Some(value) = &backend.wayland_display {
            std::env::set_var("WAYLAND_DISPLAY", value);
        }
        if let Some(value) = &backend.wayland_socket {
            std::env::set_var("WAYLAND_SOCKET", value);
        }
    }
}

impl Model {
    fn new(snapshot: Snapshot, tray_active: bool) -> Self {
        Self {
            units: snapshot.units.clone(),
            selection: snapshot.selection.clone(),
            state: snapshot.state.clone(),
            pinned: !tray_active,
            tray_host: tray_active,
            menu_open: false,
            about_open: false,
            mixer_running: snapshot.mixer_running,
            autostart: snapshot.autostart,
            window: None,
            focused: false,
            pending_position: None,
            mismatch_error: None,
            published: snapshot,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            units: self.units.clone(),
            selection: self.selection.clone(),
            state: self.state.clone(),
            mixer_running: self.mixer_running,
            autostart: self.autostart,
        }
    }

    /// Apply what the machine says.  A start, switch or stop owns the state
    /// until it finishes; a failure stays visible until a new action or until
    /// the daemon serves the unit the action asked for.
    fn apply(&mut self, snapshot: Snapshot) {
        self.units = snapshot.units;
        self.mixer_running = snapshot.mixer_running;
        self.autostart = snapshot.autostart;
        let mismatch = matches!(snapshot.state, RunState::Mismatch { .. });
        // A switch blocks in the daemon while a startup question is pending.
        // The question must replace the temporary `Starting` state even
        // though that state is marked busy.
        if self.state.busy() && !mismatch {
            return;
        }
        let failed = matches!(self.state, RunState::Failed(_));
        if !failed {
            self.selection = snapshot.selection;
        }
        if failed {
            // A daemon that still serves the old unit must not erase the
            // error that explains why the switch failed.  Keep the attempted
            // selection and clear the failure only when the daemon actually
            // serves that unit.
            let served = match &snapshot.state {
                RunState::Running(running) => {
                    let serial = running
                        .serial
                        .as_deref()
                        .filter(|serial| !serial.is_empty());
                    self.selected_unit()
                        .is_some_and(|unit| unit.matches(&running.model, serial))
                }
                _ => false,
            };
            if !served {
                return;
            }
        }
        self.state = snapshot.state;
    }

    fn served_index(&self) -> Option<usize> {
        let (model, serial) = self.state.served()?;
        let serial = serial.filter(|serial| !serial.is_empty());
        self.units
            .iter()
            .position(|unit| unit.matches(model, serial))
    }

    fn selected_unit(&self) -> Option<&Unit> {
        let model = self.selection.model.as_deref()?;
        let serial = self.selection.serial.as_deref().filter(|s| !s.is_empty());
        self.units.iter().find(|unit| unit.matches(model, serial))
    }

    fn choose(&mut self, model: String, serial: String) -> Task<Message> {
        if self.state.busy() {
            return Task::none();
        }
        self.selection = Selection {
            model: Some(model.clone()),
            serial: Some(serial.clone()),
            port: self.selection.port,
        };
        self.state = RunState::Starting(model.clone());
        std::thread::spawn(move || {
            let next = match daemon::switch_to(&model, &serial) {
                Ok(running) => {
                    let _ = daemon::save_selection(
                        &running.model,
                        running.serial.as_deref().unwrap_or(""),
                    );
                    RunState::Running(running)
                }
                Err(error) => RunState::Failed(error),
            };
            events::send(Event::Finished(next));
        });
        Task::none()
    }

}

pub fn update(state: &mut Model, message: Message) -> Task<Message> {
    let task = match message {
        Message::Event(event) => handle_event(state, event),
        Message::Focused(id) => {
            if state.window == Some(id) {
                state.focused = true;
                // X11 applies the creation-time level before the window is
                // managed; assert it again once the compositor has mapped it.
                return window::set_level(id, window::Level::AlwaysOnTop);
            }
            Task::none()
        }
        Message::Closed(id) => {
            if state.window == Some(id) {
                state.window = None;
                state.focused = false;
                // Without a tray host the window is the tray: closing it
                // (Escape past the last layer) reopens it. Only Quit,
                // which sets the daemon's quitting flag first, ends it.
                if !state.tray_host && !daemon::quitting() {
                    state.pinned = true;
                    return open_window(state);
                }
            }
            Task::none()
        }
        Message::Unfocused(id) => {
            // Some compositors send `Unfocused` before the window ever gains
            // focus.  Only a window that had focus may close on focus loss.
            if state.window == Some(id) && state.focused && !state.pinned {
                state.window = None;
                state.focused = false;
                window::close(id)
            } else {
                Task::none()
            }
        }
        // Escape dismisses one layer at a time: the menu, then the About
        // dialog, then the popup itself.
        Message::Escape => {
            if state.menu_open {
                state.menu_open = false;
                Task::none()
            } else if state.about_open {
                state.about_open = false;
                Task::none()
            } else {
                close_window(state)
            }
        }
        Message::CloseMenu => {
            state.menu_open = false;
            Task::none()
        }
        Message::CloseAbout => {
            state.about_open = false;
            Task::none()
        }
        Message::CopyEndpoint(endpoint) => iced::clipboard::write(endpoint),
        Message::Copy(value) => iced::clipboard::write(value),
        Message::OpenRepoUrl => {
            launcher::open_url(REPO_URL);
            Task::none()
        }
        Message::MismatchChoice(choice) => {
            state.mismatch_error = None;
            std::thread::spawn(move || {
                if let Err(error) = daemon::answer(choice) {
                    events::send(Event::MismatchFailed(error));
                }
                events::send(Event::Refresh);
            });
            Task::none()
        }
        Message::Noop => Task::none(),
    };
    let snapshot = state.snapshot();
    if state.published != snapshot {
        state.published = snapshot.clone();
        tray::publish(snapshot);
    }
    task
}

fn handle_event(state: &mut Model, event: Event) -> Task<Message> {
    match event {
        Event::Toggle { x, y } => {
            if let Some(id) = state.window {
                state.window = None;
                state.focused = false;
                return window::close(id);
            }
            state.pending_position =
                (x != 0 || y != 0).then(|| popup_position(x, y));
            let task = open_window(state);
            refresh();
            task
        }
        Event::Show => {
            if let Some(id) = state.window {
                return window::gain_focus(id);
            }
            let task = open_window(state);
            refresh();
            task
        }
        Event::Refresh => {
            refresh();
            Task::none()
        }
        // One popover at a time: opening either closes the other.
        Event::ToggleMenu => {
            state.menu_open = !state.menu_open;
            state.about_open = false;
            Task::none()
        }
        Event::About => {
            if state.window.is_none() {
                let task = open_window(state);
                refresh();
                state.about_open = true;
                state.menu_open = false;
                return task;
            }
            state.about_open = !state.about_open;
            state.menu_open = false;
            Task::none()
        }
        Event::Snapshot(snapshot) => {
            state.apply(snapshot);
            Task::none()
        }
        Event::Choose { model, serial } => state.choose(model, serial),
        Event::Finished(next) => {
            state.state = next;
            refresh();
            Task::none()
        }
        Event::MismatchFailed(error) => {
            state.mismatch_error = Some(error);
            Task::none()
        }
        Event::OpenSettings(page) => {
            state.menu_open = false;
            launcher::open_settings(page.as_deref());
            Task::none()
        }
        Event::ToggleSettings => {
            state.menu_open = false;
            launcher::toggle_settings();
            Task::none()
        }
        Event::OpenMixer => {
            launcher::open_mixer(served_by_pid());
            state.mixer_running = true;
            Task::none()
        }
        Event::SetMixerVisible(visible) => {
            if visible {
                launcher::open_mixer(served_by_pid());
                state.mixer_running = true;
            } else {
                launcher::hide_mixer();
                state.mixer_running = false;
            }
            Task::none()
        }
        Event::TogglePin => {
            // Without a tray host the popup stays pinned: it is the only
            // visible surface, so unpinning would strand the tray.
            if !state.tray_host {
                state.pinned = true;
                return Task::none();
            }
            state.pinned = !state.pinned;
            Task::none()
        }
        Event::ToggleAutostart => {
            let on = !launcher::autostart_enabled();
            if let Err(error) = launcher::set_autostart(on) {
                eprintln!("cannot write the autostart entry: {error}");
            }
            state.autostart = on;
            Task::none()
        }
        Event::Quit => {
            // Quit is the one place the tray owns the server lifecycle: stop
            // TCS cleanly, then leave.  The watcher is told to stand down so
            // it cannot start the server again while the stop is in flight.
            if let Err(error) = daemon::shutdown() {
                eprintln!("cannot stop TotalControl: {error}");
            }
            std::process::exit(0)
        }
    }
}

/// Re-read the machine off the UI thread.
fn refresh() {
    std::thread::spawn(|| {
        // Debounce a burst of events from one hotplug or menu open.
        std::thread::sleep(Duration::from_millis(30));
        events::send(Event::Snapshot(Snapshot::now()));
    });
}

fn open_window(state: &mut Model) -> Task<Message> {
    let target = state.pending_position.take();
    let position = match target {
        Some(point) => window::Position::Specific(point),
        None => window::Position::Default,
    };
    let settings = window::Settings {
        size: Size::new(WIDTH, HEIGHT),
        position,
        resizable: false,
        decorations: false,
        transparent: false,
        level: window::Level::AlwaysOnTop,
        ..Default::default()
    };
    let (id, task) = window::open(settings);
    state.window = Some(id);
    state.focused = false;
    task.then(move |_| {
        // Re-assert both after the compositor has mapped the window: X11
        // drops the creation-time level, and an explicit move makes the
        // placement stick under XWayland.
        let level = window::set_level::<Message>(id, window::Level::AlwaysOnTop);
        match target {
            Some(point) => Task::batch([level, window::move_to::<Message>(id, point)]),
            None => level,
        }
    })
    .discard()
}

fn close_window(state: &mut Model) -> Task<Message> {
    state.focused = false;
    match state.window.take() {
        Some(id) => window::close(id),
        None => Task::none(),
    }
}

/// Place the popup against the icon.  A tray in the lower half of the screen
/// gets the popup above the icon; an upper tray gets it below.  An icon near
/// the right edge gets a right-aligned popup, one near the left edge a
/// left-aligned popup.  The compositor ignores this on native Wayland.
fn popup_position(x: i32, y: i32) -> Point {
    let (x, y) = (x as f32, y as f32);
    let gap = 8.0;
    let left = if x >= WIDTH { x - WIDTH + 16.0 } else { x + gap };
    let top = if y >= HEIGHT { y - HEIGHT - gap } else { y + gap };
    Point::new(left.max(0.0), top.max(0.0))
}

pub fn subscription(_state: &Model) -> Subscription<Message> {
    Subscription::batch([
        events::subscription().map(Message::Event),
        window::events().map(|(id, event)| match event {
            window::Event::Focused => Message::Focused(id),
            window::Event::Closed => Message::Closed(id),
            window::Event::Unfocused => Message::Unfocused(id),
            _ => Message::Noop,
        }),
        iced::event::listen_with(global_event),
    ])
}

fn global_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::Escape),
        _ => None,
    }
}

pub fn view(state: &Model, _window: window::Id) -> Element<'_, Message> {
    let mut body = column![header(state), Space::new().height(12)].spacing(0);
    if let Some(pending) = state.state.mismatch() {
        body = body.push(mismatch(pending, state.mismatch_error.as_deref()));
        body = body.push(Space::new().height(12));
    }
    body = body.push(
        scrollable(
            column![
                section("DEVICES"),
                devices(state),
                Space::new().height(16),
                section("REMOTE"),
                remote(state),
                Space::new().height(16),
                section("MIXER GUI"),
                mixer(state),
            ]
            .spacing(8),
        )
        .height(Length::Fill),
    );
    let base: Element<'_, Message> = container(body.height(Length::Fill))
        .style(popup_style)
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .into();
    // One popover at a time.  Each is an overlay with a scrim, so a click
    // outside its card closes it and a click inside is captured by the card.
    if state.menu_open {
        stack(vec![base, menu_layer(state)]).into()
    } else if state.about_open {
        stack(vec![base, about_layer()]).into()
    } else {
        base
    }
}

fn header(state: &Model) -> Element<'_, Message> {
    let color = state_color(&state.state);
    let dot = container(Space::new().width(10).height(10))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border::default().rounded(5),
            ..Default::default()
        });
    // The state word is the first line.  The identity (model and serial) is
    // the second line when a unit is served; otherwise the reason.
    let mut labels = column![text(state.state.title()).size(18).color(TEXT)];
    if let Some(identity) = state.state.identity() {
        labels = labels.push(text(identity).size(16).color(TEXT_SEC));
    } else {
        let detail = state.state.detail();
        if !detail.is_empty() {
            labels = labels.push(text(detail).size(16).color(TEXT_SEC));
        }
    }
    if let Some(warning) = state.state.sync_warning() {
        labels = labels.push(
            row![
                error_box(warning.to_string(), AMBER),
                copy_button("Copy", warning.to_string()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    let labels = labels.spacing(2);
    row![
        dot,
        labels,
        Space::new().width(Length::Fill),
        icon_button(
            Glyph::Settings,
            TEXT,
            "Settings",
            Message::Event(Event::ToggleSettings),
        ),
        icon_button(
            Glyph::Pin(state.pinned),
            if state.pinned { TEXT } else { TEXT_SEC },
            if state.pinned { "Unpin" } else { "Keep open" },
            Message::Event(Event::TogglePin),
        ),
        icon_button(
            Glyph::Menu,
            TEXT,
            "Menu",
            Message::Event(Event::ToggleMenu),
        ),
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

/// The startup question: the decoded differences and the three choices.
fn mismatch<'a>(
    pending: &'a daemon::Mismatch,
    error: Option<&'a str>,
) -> Element<'a, Message> {
    let mut list = column![].spacing(6);
    for group in &pending.groups {
        list = list.push(text(group.label.clone()).size(15).color(TEXT_SEC));
        for item in &group.items {
            list = list.push(
                row![
                    text("•").size(15).color(TEXT_SEC),
                    text(item.clone()).size(15).color(TEXT).width(Length::Fill),
                ]
                .spacing(6),
            );
        }
        list = list.push(Space::new().height(4));
    }
    let items: Element<'_, Message> = if pending.items().len() > 6 {
        scrollable(list).height(Length::Fixed(280.0)).into()
    } else {
        list.into()
    };
    let report = mismatch_report(pending, error);
    let mut card = column![
        row![
            text(format!("Startup mismatch — {}", pending.model))
                .size(18)
                .color(TEXT)
                .width(Length::Fill),
            copy_button("Copy details", report),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        text("The device and TCS-state differ. Choose which state to keep.")
            .size(14)
            .color(TEXT_SEC),
        items,
    ]
    .spacing(8);
    if let Some(error) = pending.error.as_deref().or(error) {
        card = card.push(
            row![
                error_box(error.to_string(), RED),
                copy_button("Copy", error.to_string()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    if pending.applying {
        card = card.push(text("Applying the chosen state…").size(14).color(AMBER));
    }
    let enabled = !pending.applying;
    for (label, choice) in [
        ("Use TotalControl settings", "totalcontrol"),
        ("Use device settings", "device"),
        (
            "Always use TotalControl settings and do not ask again",
            "always",
        ),
    ] {
        let mut face = button(text(label).size(15).width(Length::Fill))
            .style(menu_button)
            .width(Length::Fill)
            .padding([6, 10]);
        if enabled {
            face = face.on_press(Message::MismatchChoice(choice));
        }
        card = card.push(face);
    }
    container(card)
        .style(card_style)
        .padding(10)
        .width(Length::Fill)
        .into()
}

/// A bounded error box with a scrollbar, so a long diagnostic cannot grow
/// the popup or the mismatch card.
fn error_box(value: String, color: Color) -> Element<'static, Message> {
    let body = text(value).size(13).color(color).width(Length::Fill);
    container(scrollable(body).height(Length::Fixed(72.0)))
        .style(list_style)
        .padding([4, 6])
        .width(Length::Fill)
        .into()
}

/// A compact clipboard action for a message the user needs to share.
fn copy_button(label: &str, value: String) -> Element<'static, Message> {
    button(text(label.to_string()).size(13))
        .style(menu_button)
        .padding([3, 7])
        .on_press(Message::Copy(value))
        .into()
}

/// The pending mismatch as plain text, for the clipboard.
fn mismatch_report(pending: &daemon::Mismatch, error: Option<&str>) -> String {
    let mut out = format!("Startup mismatch — {}\n", pending.model);
    for group in &pending.groups {
        out.push_str(&format!("{}:\n", group.label));
        for item in &group.items {
            out.push_str(&format!("  • {item}\n"));
        }
    }
    if let Some(error) = pending.error.as_deref().or(error) {
        out.push_str(&format!("Error: {error}\n"));
    }
    out
}

fn devices(state: &Model) -> Element<'_, Message> {
    if state.units.is_empty() {
        return text("No device detected").size(15).color(TEXT_SEC).into();
    }
    let served = state.served_index();
    let mut rows = column![].spacing(6);
    for (index, unit) in state.units.iter().enumerate() {
        rows = rows.push(device_row(unit, index, served.filter(|s| *s == index)));
    }
    // Up to three present units sit inline.  Four or more go into a bordered,
    // scrollable list so the card keeps one height no matter how many units
    // a hub reports.
    if state.units.len() <= 3 {
        return rows.into();
    }
    container(scrollable(rows).height(Length::Fixed(150.0)))
        .style(list_style)
        .padding(8)
        .width(Length::Fill)
        .into()
}

fn device_row(unit: &Unit, index: usize, selected: Option<usize>) -> Element<'_, Message> {
    if unit.compatible {
        let model = unit.name().to_string();
        let serial = unit.serial.clone();
        radio(
            unit.label(),
            index,
            selected,
            move |_| {
                Message::Event(Event::Choose {
                    model: model.clone(),
                    serial: serial.clone(),
                })
            },
        )
        .text_size(13)
        .width(Length::Fill)
        .into()
    } else {
        // A present unit with a driver this build cannot serve stays listed
        // with its warning: it is never silently hidden.
        row![
            text("○").size(15).color(TEXT_SEC),
            text(unit.label()).size(15).color(TEXT_SEC),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }
}

fn remote(state: &Model) -> Element<'_, Message> {
    let remote = state.state.remote();
    let clients = match remote.clients.len() {
        0 => "none".to_string(),
        count => format!("{count} · {}", remote.clients.join(", ")),
    };
    let endpoint = remote.endpoint.clone();
    column![
        row![
            text("Endpoint").size(15).color(TEXT_SEC),
            Space::new().width(Length::Fill),
            text(remote.endpoint).size(15).color(TEXT),
        ],
        row![
            text("Clients").size(15).color(TEXT_SEC),
            Space::new().width(Length::Fill),
            text(clients).size(15).color(TEXT),
        ],
        row![
            Space::new().width(Length::Fill),
            button(text("Copy endpoint").size(16))
                .style(menu_button)
                .padding([4, 8])
                .on_press(Message::CopyEndpoint(endpoint)),
        ],
    ]
    .spacing(6)
    .into()
}

/// The running server's pid, when one answers. A GUI launched from the
/// tray carries it as `--served-by` so it dies with that server; with no
/// server the GUI is a pure client and reconnects when one appears.
fn served_by_pid() -> Option<u32> {
    match daemon::probe() {
        crate::daemon::Probe::Running(running) => Some(running.pid),
        crate::daemon::Probe::NoDevice { pid, .. }
        | crate::daemon::Probe::Mismatch { pid, .. } => Some(pid),
        crate::daemon::Probe::Stopped => None,
    }
}

fn mixer(state: &Model) -> Element<'_, Message> {
    // The checkbox is live state, not a preference: checked while a GUI
    // process runs (visible or minimized), empty when none runs. Checking
    // launches or shows it; unchecking hides it, which closes the GUI in
    // link mode. The server-launched GUI needs no tray action.
    checkbox(state.mixer_running)
        .label("Run TotalControl GUI")
        .on_toggle(|visible| Message::Event(Event::SetMixerVisible(visible)))
        .style(checkbox_style)
        .size(20)
        .text_size(15)
        .into()
}

fn menu(state: &Model) -> Element<'_, Message> {
    let mut items = column![].spacing(4);
    items = items.push(menu_row(
        if state.autostart {
            "Autostart minimized ✓"
        } else {
            "Autostart minimized"
        },
        true,
        Message::Event(Event::ToggleAutostart),
    ));
    items = items.push(menu_row(
        "About",
        true,
        Message::Event(Event::About),
    ));
    items = items.push(menu_row("Quit", true, Message::Event(Event::Quit)));
    container(items)
        .style(card_style)
        .padding(6)
        .width(Length::Fill)
        .into()
}

/// The menu popover: a click-catching scrim under the card.  A click on the
/// scrim closes the menu; a click inside the card is captured first.
fn menu_layer(state: &Model) -> Element<'_, Message> {
    let card: Element<'_, Message> = opaque(
        container(menu(state))
            .style(card_style)
            .padding(6)
            .width(Length::Fixed(240.0)),
    );
    opaque(
        mouse_area(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .align_y(Alignment::Start)
                .padding([52.0, 12.0])
                .style(scrim_style),
        )
        .on_press(Message::CloseMenu),
    )
}

/// The About dialog: the product, its version and the repository, drawn above
/// a scrim that closes it.
fn about_layer() -> Element<'static, Message> {
    let card: Element<'_, Message> = opaque(
        container(about_card())
            .style(card_style)
            .padding(18)
            .width(Length::Fixed(320.0)),
    );
    opaque(
        mouse_area(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(scrim_style),
        )
        .on_press(Message::CloseAbout),
    )
}

fn about_card() -> Element<'static, Message> {
    column![
        text("About").size(18).color(TEXT),
        text("TotalControl").size(17).color(TEXT).width(Length::Fill),
        text(format!("Version {}", version())).size(15).color(TEXT_SEC),
        text("Fireface transport, mixer server and tray.").size(15).color(TEXT_SEC),
        button(text(REPO_URL).size(15).color(GREEN))
            .style(menu_button)
            .padding([4, 0])
            .on_press(Message::OpenRepoUrl),
        Space::new().height(4),
        button(text("Close").size(15).width(Length::Fill))
            .style(menu_button)
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::CloseAbout),
    ]
    .spacing(8)
    .width(Length::Fill)
    .into()
}

/// The shipped revision: `0.1.0` is shown as `0.1`.
fn version() -> String {
    let raw = env!("CARGO_PKG_VERSION");
    raw.strip_suffix(".0").unwrap_or(raw).to_string()
}

fn menu_row(label: &str, enabled: bool, message: Message) -> Element<'_, Message> {
    let text = text(label.to_string()).size(15).width(Length::Fill);
    let mut button = button(text).style(menu_button).width(Length::Fill);
    if enabled {
        button = button.on_press(message);
    }
    button.into()
}

fn icon_button(
    glyph: Glyph,
    color: Color,
    tip: &str,
    message: Message,
) -> Element<'_, Message> {
    let face = button(icons::view(glyph, ICON, color))
        .style(icon_button_style)
        .padding([3, 4])
        .on_press(message);
    tooltip(
        face,
        text(tip).size(15),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .into()
}

fn section(label: &str) -> Element<'_, Message> {
    text(label.to_string())
        .size(16)
        .color(TEXT_SEC)
        .into()
}

fn state_color(state: &RunState) -> Color {
    match state {
        RunState::Running(_) => GREEN,
        RunState::Mismatch { .. } => AMBER,
        RunState::NoDevice { .. } => AMBER,
        RunState::Starting(_) => AMBER,
        RunState::Failed(_) => RED,
        RunState::Stopped => TEXT_SEC,
    }
}

fn popup_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(BG.into()),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(CARD.into()),
        border: Border::default().rounded(8),
        ..Default::default()
    }
}

/// The bordered, scrollable list that holds four or more present units.
fn list_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Color { a: 0.35, ..BG }.into()),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// The dimming scrim under a popover.  It catches the click that closes the
/// popover and keeps the surface beneath from receiving it.
fn scrim_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color {
            a: 0.45,
            ..Color::BLACK
        })),
        ..Default::default()
    }
}

fn icon_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => {
            Some(Color { a: 0.14, ..TEXT }.into())
        }
        _ => None,
    };
    button::Style {
        background,
        text_color: TEXT,
        border: Border::default().rounded(6),
        ..Default::default()
    }
}

/// A high-contrast checkbox for the popup surface.  The default iced dark
/// theme draws the outline close to the card fill, which makes an unchecked
/// box hard to find.  The fill stays the card colour; only the outline and
/// mark are strengthened.
fn checkbox_style(_theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    use iced::widget::checkbox::Status;
    let disabled = matches!(status, Status::Disabled { .. });
    let hovered = matches!(status, Status::Hovered { .. });
    checkbox::Style {
        background: iced::Background::Color(if hovered && !disabled {
            Color { a: 0.10, ..TEXT }
        } else {
            CARD
        }),
        icon_color: if disabled { TEXT_SEC } else { GREEN },
        border: Border {
            color: if disabled { TEXT_SEC } else { TEXT },
            width: 1.5,
            radius: 4.0.into(),
        },
        text_color: Some(if disabled { TEXT_SEC } else { TEXT }),
    }
}

fn menu_button(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => {
            Some(Color { a: 0.10, ..TEXT }.into())
        }
        _ => None,
    };
    button::Style {
        background,
        text_color: TEXT,
        border: Border::default().rounded(6),
        ..Default::default()
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn the_mismatch_report_carries_the_items_and_the_error() {
        let pending = crate::daemon::Mismatch {
            model: "Fireface UCX".into(),
            serial: None,
            unit: "unit".into(),
            groups: vec![crate::daemon::MismatchGroup {
                id: "channel_fx".into(),
                label: "Channel and FX settings".into(),
                items: vec!["AN1 gain: device 12, TotalControl 0".into()],
            }],
            error: Some("write timed out".into()),
            applying: false,
        };
        let report = super::mismatch_report(&pending, None);
        assert!(report.contains("Fireface UCX"));
        assert!(report.contains("Channel and FX settings"));
        assert!(report.contains("AN1 gain"));
        assert!(report.contains("write timed out"));
    }

    #[test]
    fn the_about_revision_trims_a_trailing_zero() {
        assert_eq!(super::version(), "0.1");
    }
}
