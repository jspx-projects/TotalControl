//! The TotalControl settings application.
//!
//! One process owns every settings window.  The tray opens either the tabbed
//! window with all pages or one page in its own window.  Every window shares
//! one settings document and one writer.
//!
//! Audio asks TotalControl for the device.  The OSC, MIDI and TotalControl
//! pages read and write the TCS settings pages through the daemon socket;
//! TCS settings are authoritative.  The Remote page reads the listener
//! and users through the same socket.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::widget::{
    button, checkbox, column, container, pick_list, radio, row, rule, scrollable, slider,
    text, text_input, Space,
};
use iced::{window, Color, Element, Length, Task};

use crate::controllers::discover::MidiDevice;
use crate::controllers::load::LoadedProtocol;
use crate::controllers::map::ControllerMap;
use crate::dialog;
use crate::engine::EngineSnapshot;
use crate::instance;
use crate::model::{ControllerValue, OscDialect, Settings, SyncDirection};
use crate::td::{self, AudioSnapshot};
use crate::theme;
use totalcontrol_core::latency::{self, Personality};

/// Which settings page a surface shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Audio,
    Osc,
    Midi,
    TotalControl,
    Remote,
}

/// The tab order in the tabbed window.
pub const TABS: [Page; 5] = [
    Page::Audio,
    Page::Osc,
    Page::Midi,
    Page::TotalControl,
    Page::Remote,
];

impl Page {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "audio" => Some(Self::Audio),
            "osc" | "osc-classic" | "osc-global" => Some(Self::Osc),
            "midi" => Some(Self::Midi),
            "totalcontrol" | "tc" | "startup" => Some(Self::TotalControl),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }

    /// The name the single-instance socket carries.
    pub fn id(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Osc => "osc",
            Self::Midi => "midi",
            Self::TotalControl => "totalcontrol",
            Self::Remote => "remote",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Audio => "Audio Config",
            Self::Osc => "OSC",
            Self::Midi => "MIDI",
            Self::TotalControl => "TotalControl",
            Self::Remote => "Remote",
        }
    }

    fn size(self) -> (f32, f32) {
        match self {
            Self::Audio => (780.0, 680.0),
            Self::Osc => (560.0, 520.0),
            Self::Midi => (600.0, 760.0),
            Self::TotalControl => (600.0, 640.0),
            Self::Remote => (460.0, 420.0),
        }
    }
}

/// One request from the command line or the single-instance socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Open the tabbed window, or bring it forward.
    ShowAll,
    /// Open one page in its own window, or bring it forward.
    Show(Page),
    /// Close every settings window, or open the tabbed window when none is
    /// open.  The tray's settings gear sends this so a second click closes.
    Toggle,
    /// Close every settings window.
    Hide,
}

impl Command {
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        match words.next()? {
            "show" => match words.next()? {
                "all" => Some(Self::ShowAll),
                name => Page::parse(name).map(Self::Show),
            },
            "toggle" => Some(Self::Toggle),
            "hide" => Some(Self::Hide),
            _ => None,
        }
    }

    pub fn line(self) -> String {
        match self {
            Self::ShowAll => "show all".into(),
            Self::Show(page) => format!("show {}", page.id()),
            Self::Toggle => "toggle".into(),
            Self::Hide => "hide".into(),
        }
    }

    fn surface(self) -> Option<Surface> {
        match self {
            // A fresh `toggle` has no windows yet, so it opens the tabbed
            // window.  A forwarded toggle is handled by `update`.
            Self::ShowAll | Self::Toggle => Some(Surface::All { tab: Page::Audio }),
            Self::Show(page) => Some(Surface::Single(page)),
            Self::Hide => None,
        }
    }
}

/// What one window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Every page, with the selected tab.
    All { tab: Page },
    /// One page without a tab strip.
    Single(Page),
}

impl Surface {
    fn same_kind(self, other: Self) -> bool {
        match (self, other) {
            (Self::All { .. }, Self::All { .. }) => true,
            (Self::Single(left), Self::Single(right)) => left == right,
            _ => false,
        }
    }
}

/// The TotalControl rows TotalControl owns until the mixer moves to TD.
#[derive(Debug, Clone, Default)]
struct MixerPrefs {
    surround_51: bool,
    surround_71: bool,
    vu_release_db_s: Option<u32>,
}

pub struct State {
    surfaces: HashMap<window::Id, Surface>,
    settings: Settings,
    audio: Option<AudioSnapshot>,
    audio_error: Option<String>,
    remote: Option<td::RemoteInfo>,
    remote_port_text: String,
    users: Vec<serde_json::Value>,
    controllers: Vec<MidiDevice>,
    protocols: Vec<LoadedProtocol>,
    selected_device: usize,
    mixer: Option<MixerPrefs>,
    engine: Option<EngineSnapshot>,
    diagnostics: Option<serde_json::Value>,
    diagnostics_base: Option<serde_json::Value>,
    diagnostics_perrun_base: Option<serde_json::Value>,
    diagnostics_run_seq: Option<u64>,
    engine_loading: bool,
    scale: f32,
    /// The last pitch value sent to the device during a slider drag.
    pitch_sent: Option<f32>,
    pitch_sent_at: Option<Instant>,
    /// The latest dragged pitch value not yet sent (coalesced; Tick flushes).
    pitch_pending: Option<f32>,
    /// Recent `(rate, period, delay)` samples for the averaged latency
    /// display. The live queue delay cycles between one and two periods, so
    /// a single instantaneous sample swings by a whole period and inverts
    /// the ordering between buffer settings; the mean of the last four
    /// samples at the same rate and period does not.
    latency_playback_samples: Vec<(u32, u32, u32)>,
    latency_capture_samples: Vec<(u32, u32, u32)>,
    /// The pending startup mismatch question, when TCS is waiting for an
    /// answer before it serves the device.
    mismatch: Option<td::MismatchPending>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Close(window::Id),
    Closed(window::Id),
    Focused(window::Id),
    Command(Command),
    SelectTab(window::Id, Page),
    Noop,
    Tick,
    EngineLoaded(EngineSnapshot),
    DiagnosticsLoaded(Result<AudioSnapshot, String>),
    MismatchLoaded(Result<Option<td::MismatchPending>, String>),
    MismatchAnswer(&'static str),
    MismatchAnswered(Result<(), String>),
    ResetDiagnostics,
    AudioRetry,
    AudioLoaded(Result<AudioSnapshot, String>),
    AudioField(&'static str, f64),
    AudioToggle(&'static str, bool),
    AudioClock(String),
    AudioRate(u32),
    EngineQuantum(u32),
    EngineSourceLock(bool),
    AudioLineRef(&'static str, u16),
    PitchCommitted(f32),
    AudioApply(&'static str),
    ControllersEnabled(bool),
    SelectControllerDevice(usize),
    ControllerIn(usize, bool),
    ControllerOut(usize, bool),
    ControllerProtocol(usize, String),
    ControllerOption {
        protocol: String,
        key: String,
        value: ControllerValue,
    },
    ControllerAssignment {
        protocol: String,
        control: String,
        action: String,
    },
    ResetControllerKeys(String),
    OscEnabled(bool),
    OscMode(OscDialect),
    OscRecv(String),
    OscSend(String),
    OscHost(String),
    SetSyncDirection(SyncDirection),
    SetAlwaysInit(bool),
    SetAudioPerformance(bool),
    SetAudioPerfMaxSleep(i32),
    OscPageLoaded(Option<serde_json::Value>),
    MidiPageLoaded(Option<serde_json::Value>),
    StartupPageLoaded(Option<serde_json::Value>),
    RemoteLoaded(Option<td::RemoteInfo>),
    UsersLoaded(Vec<serde_json::Value>),
}

impl State {
    fn new() -> Self {
        let settings = Settings::default();
        let mixer = read_mixer_prefs(&settings, None);
        Self {
            surfaces: HashMap::new(),
            settings,
            audio: None,
            audio_error: None,
            remote: None,
            remote_port_text: totalcontrol_core::tray_config::port().to_string(),
            users: Vec::new(),
            controllers: Vec::new(),
            protocols: Vec::new(),
            selected_device: 0,
            mixer,
            engine: None,
            diagnostics: None,
            diagnostics_base: None,
            diagnostics_perrun_base: None,
            diagnostics_run_seq: None,
            engine_loading: false,
            scale: 1.0,
            pitch_sent: None,
            pitch_sent_at: None,
            pitch_pending: None,
            latency_playback_samples: Vec::new(),
            latency_capture_samples: Vec::new(),
            mismatch: None,
        }
    }

    fn boot(&self) -> Task<Message> {
        Task::batch([
            Task::perform(async { td::get() }, Message::AudioLoaded),
            Task::perform(async { td::remote() }, Message::RemoteLoaded),
            Task::perform(async { td::users().unwrap_or_default() }, Message::UsersLoaded),
            Task::perform(async { td::page_get("osc").ok() }, Message::OscPageLoaded),
            Task::perform(async { td::page_get("midi").ok() }, Message::MidiPageLoaded),
            Task::perform(
                async { td::page_get("startup").ok() },
                Message::StartupPageLoaded,
            ),
            Task::perform(async { EngineSnapshot::read(None) }, Message::EngineLoaded),
        ])
    }

    /// Whether a window is showing the Audio Config tab.
    fn audio_surface_open(&self) -> bool {
        self.surfaces.values().any(|surface| match surface {
            Surface::All { tab } => *tab == Page::Audio,
            Surface::Single(page) => *page == Page::Audio,
        })
    }

    /// Push the edited pages to TCS, which owns the settings store, and
    /// adopt the pages TCS reports back.  The startup page names the
    /// served unit, so it is sent only while a unit is served.
    fn save(&mut self) {
        match td::page_set("osc", &self.settings.osc_change()) {
            Ok(page) => self.settings.apply_osc_page(&page),
            Err(error) => eprintln!("cannot save the OSC settings: {error}"),
        }
        match td::page_set("midi", &self.settings.midi_change()) {
            Ok(page) => self.settings.apply_midi_page(&page),
            Err(error) => eprintln!("cannot save the MIDI settings: {error}"),
        }
        if self.audio.is_some() {
            if let Some(key) = self.unit_key() {
                let change = self.settings.startup_change(&key);
                match td::page_set("startup", &change) {
                    Ok(page) => self.settings.apply_startup_page(&key, &page),
                    Err(error) => eprintln!("cannot save the startup settings: {error}"),
                }
            }
        }
    }

    fn controller_key(&self, device: &MidiDevice) -> String {
        let card_id = self.audio.as_ref().and_then(|a| a.card_id.clone()).unwrap_or_default();
        crate::controllers::discover::persistence_key(&self.controllers, device, &card_id)
    }

    /// The unit the TotalControl page edits: the open unit when the daemon
    /// serves one, otherwise the unit the host settings last selected.
    fn unit_key(&self) -> Option<String> {
        match &self.audio {
            Some(audio) if !audio.model.is_empty() => Some(totalcontrol_core::workspace::unit_key(
                &audio.model,
                audio.serial.as_deref(),
            )),
            _ => self.settings.active_unit.clone(),
        }
    }

    fn title(&self, id: window::Id) -> String {
        match self.surfaces.get(&id) {
            Some(Surface::Single(page)) => page.title().to_string(),
            _ => "TotalControl Settings".into(),
        }
    }

    /// Keep the driver diagnostics and the baselines that make their counters
    /// mean "since this window opened" and "this engine run".
    fn apply_diagnostics(&mut self, diagnostics: Option<serde_json::Value>) {
        let Some(diagnostics) = diagnostics.filter(|value| !value.is_null()) else {
            self.diagnostics = None;
            self.diagnostics_base = None;
            self.diagnostics_perrun_base = None;
            self.diagnostics_run_seq = None;
            return;
        };
        let run_seq = diagnostics.get("run_seq").and_then(|value| value.as_u64());
        if self.diagnostics_run_seq != run_seq {
            self.diagnostics_run_seq = run_seq;
            self.diagnostics_perrun_base = Some(diagnostics.clone());
        }
        if self.diagnostics_base.is_none() {
            self.diagnostics_base = Some(diagnostics.clone());
        }
        self.diagnostics = Some(diagnostics);
    }
}

pub fn run(initial: Command) -> iced::Result {
    iced::daemon(
        move || {
            let mut state = State::new();
            state.engine_loading = true;
            let task = match initial.surface() {
                Some(surface) => Task::batch([state.boot(), show(&mut state, surface)]),
                None => state.boot(),
            };
            (state, task)
        },
        update,
        view,
    )
    .title(|state: &State, id| state.title(id))
    .theme(|_: &State, _| iced::Theme::Dark)
    .antialiasing(false)
    .subscription(subscription)
    .run()
}

/// Show a surface, or bring the matching window forward.
fn show(state: &mut State, surface: Surface) -> Task<Message> {
    if let Some((id, _)) = state
        .surfaces
        .iter()
        .find(|(_, existing)| existing.same_kind(surface))
    {
        return window::gain_focus(*id);
    }
    let (id, task) = window::open(window_settings(surface));
    state.surfaces.insert(id, surface);
    task.discard()
}

fn window_settings(surface: Surface) -> window::Settings {
    // The Audio surfaces open three lines taller than the panel needs at
    // scale 1, so the full panel is visible without a scrollbar.
    let (width, height, min_width) = match surface {
        Surface::All { .. } => (820.0, 1024.0, 640.0),
        Surface::Single(Page::Audio) => (780.0, 1024.0, 700.0),
        Surface::Single(page) => {
            let (width, height) = page.size();
            (width, height, 340.0)
        }
    };
    window::Settings {
        size: iced::Size::new(width, height),
        min_size: Some(iced::Size::new(min_width, 240.0)),
        ..Default::default()
    }
}

fn subscription(state: &State) -> iced::Subscription<Message> {
    let mut subscriptions = vec![
        instance::subscription().map(Message::Command),
        window::events().map(|(id, event)| match event {
            window::Event::Closed => Message::Closed(id),
            window::Event::Focused => Message::Focused(id),
            _ => Message::Noop,
        }),
    ];
    if state.audio_surface_open() {
        subscriptions.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
    }
    iced::Subscription::batch(subscriptions)
}

/// Close every window and end the process.
fn close_all(state: &mut State) -> Task<Message> {
    let mut tasks: Vec<Task<Message>> = state
        .surfaces
        .keys()
        .copied()
        .map(window::close)
        .collect();
    state.surfaces.clear();
    instance::remove_socket();
    tasks.push(iced::exit());
    Task::batch(tasks)
}

/// The startup direction and mixer preferences TotalControl last saved.
fn read_mixer_prefs(settings: &Settings, unit: Option<&str>) -> Option<MixerPrefs> {
    let key = unit.or(settings.active_unit.as_deref())?;
    let path = settings
        .units
        .get(key)
        .and_then(|entry| entry.get("current_workspace"))
        .and_then(|value| value.as_str())
        .map(PathBuf::from)
        .unwrap_or_else(|| totalcontrol_core::workspace::current_path(key));
    let path = if path.is_absolute() {
        path
    } else {
        totalcontrol_core::workspace::data_dir().join(path)
    };
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(MixerPrefs {
        surround_51: value
            .get("surround_51")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        surround_71: value
            .get("surround_71")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        vu_release_db_s: value
            .get("vu_release_db_s")
            .and_then(|value| value.as_u64())
            .map(|value| value as u32),
    })
}

/// The label column used by the settings cards.  It matches the Audio Config
/// inspector in TotalControl, so controls start at the same place in every
/// row.
const LABEL_W: f32 = 140.0;

fn caption(
    label: impl Into<String>,
    editable: bool,
    label_w: f32,
    scale: f32,
) -> Element<'static, Message> {
    text(label.into())
        .color(if editable {
            theme::text_primary()
        } else {
            theme::text_sec()
        })
        .size(theme::TEXT_DIALOG * scale)
        .width(Length::Fixed(label_w * scale))
        .into()
}

/// A pick list at the shared listbox width of its stack (GUI-SPEC
/// §16.11.1): every listbox in one stack takes that width — the widest
/// entry among the stack's listboxes plus the chrome constant. A
/// listbox never fills the stack beyond that width.
fn pick_field_sized<'a>(
    p: iced::widget::PickList<'a, String, Vec<String>, String, Message>,
    width: f32,
    scale: f32,
) -> Element<'a, Message> {
    p.style(theme::pick_list)
        .menu_style(theme::menu)
        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
        .text_size(theme::TEXT_DIALOG * scale)
        .width(Length::Fixed(width))
        .into()
}

fn readout(value: impl Into<String>, scale: f32) -> Element<'static, Message> {
    text(value.into())
        .color(theme::text_sec())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

fn right_read_row(
    label: impl Into<String>,
    value: impl Into<String>,
    label_w: f32,
    scale: f32,
) -> Element<'static, Message> {
    row![
        caption(label, false, label_w, scale),
        Space::new().width(Length::Fill),
        readout(value, scale)
    ]
    .spacing(theme::SPACE_MD * scale)
    .align_y(iced::Alignment::Center)
    .into()
}

/// The Audio Config inspector's square check button: a 24 px toggle with a
/// checked glyph, matching the device panel.
fn device_check_control(
    on: bool,
    message: Message,
    editable: bool,
    scale: f32,
) -> Element<'static, Message> {
    // Device rows use the same checkbox primitive as every other dialog row:
    // gray outline when unchecked or disabled, white outline when checked and
    // active (GUI spec §1.1 and §17.1).
    let mut check = checkbox(on)
        .text_size(theme::TEXT_DIALOG * scale)
        .style(theme::checkbox);
    if editable {
        check = check.on_toggle(move |_| message.clone());
    }
    check.into()
}

/// A device checkbox row (GUI-SPEC §16.11 level 4): the box and its label
/// stand together in the first stack.
fn device_check_row(
    label: impl Into<String>,
    on: bool,
    message: Message,
    editable: bool,
    scale: f32,
) -> Element<'static, Message> {
    let mut check = checkbox(on)
        .label(label.into())
        .text_size(theme::TEXT_DIALOG * scale)
        .style(theme::checkbox);
    if editable {
        check = check.on_toggle(move |_| message.clone());
    }
    check.into()
}

/// A checkbox row (GUI-SPEC §16.11 level 4): the box and its label stand
/// together in the first stack. A checkbox row determines no stack width.
fn check_row(
    label: impl Into<String>,
    on: bool,
    message: Message,
    editable: bool,
    scale: f32,
) -> Element<'static, Message> {
    let mut check = checkbox(on)
        .label(label.into())
        .text_size(theme::TEXT_DIALOG * scale)
        .style(theme::checkbox);
    if editable {
        check = check.on_toggle(move |_| message.clone());
    }
    check.into()
}

/// The device's actual clock: the open PCM's rate when a stream runs (the
/// running truth), the reported device rate when idle, else the nominal rate
/// with pitch applied on the internal clock.
fn actual_rate(audio: &AudioSnapshot, engine: Option<&EngineSnapshot>) -> u32 {
    if let Some(rate) = engine
        .and_then(|engine| engine.stream.map(|stream| stream.rate))
        .filter(|rate| *rate > 0)
    {
        return rate;
    }
    if let Some(rate) = audio.current_rate.filter(|rate| *rate > 0) {
        return rate;
    }
    let base = audio.sample_rate;
    if base == 0 {
        return 0;
    }
    if audio.clock_source == "Internal" {
        (base as f64 * (1.0 + audio.pitch_percent as f64 / 100.0)).round() as u32
    } else {
        base
    }
}

/// A nominal rate in the mixer GUI's form: `48 kHz`, `44.1 kHz`.
fn rate_label(hz: u32) -> String {
    if hz % 1000 == 0 {
        format!("{} kHz", hz / 1000)
    } else {
        format!("{:.1} kHz", hz as f32 / 1000.0)
    }
}

/// An exact rate with a thousands separator, for the readout that must show
/// the truth even when pitch detunes the clock.
fn hz_label(hz: u32) -> String {
    if hz == 0 {
        return "\u{2014}".into();
    }
    let digits = hz.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped} Hz")
}

fn refresh_devices(state: &mut State) {
    state.protocols = crate::controllers::load::load_all();
    let card_id = state
        .audio
        .as_ref()
        .and_then(|audio| audio.card_id.clone())
        .unwrap_or_default();
    state.controllers = crate::controllers::discover::controller_devices(&card_id);
    state.selected_device = state.selected_device.min(state.controllers.len().saturating_sub(1));
}

pub fn update(state: &mut State, message: Message) -> Task<Message> {
    match message {
        Message::Close(id) => {
            state.surfaces.remove(&id);
            if state.surfaces.is_empty() {
                instance::remove_socket();
                return Task::batch([window::close(id), iced::exit()]);
            }
            return window::close(id);
        }
        Message::Closed(id) => {
            state.surfaces.remove(&id);
            if state.surfaces.is_empty() {
                instance::remove_socket();
                return iced::exit();
            }
            return Task::none();
        }
        Message::Focused(_) => {
            let totalcontrol = state.surfaces.values().any(|surface| match surface {
                Surface::All { tab } => *tab == Page::TotalControl,
                Surface::Single(page) => *page == Page::TotalControl,
            });
            if totalcontrol {
                let key = state.unit_key();
                state.mixer = read_mixer_prefs(&state.settings, key.as_deref());
            }
            if state.audio_surface_open() && !state.engine_loading {
                state.engine_loading = true;
                let card_id = state.audio.as_ref().and_then(|audio| audio.card_id.clone());
                return Task::perform(
                    async move { EngineSnapshot::read(card_id.as_deref()) },
                    Message::EngineLoaded,
                );
            }
            return Task::none();
        }
        Message::Tick => {
            if !state.audio_surface_open() {
                return Task::none();
            }
            let mut tasks = vec![Task::perform(
                async { td::get() },
                Message::DiagnosticsLoaded,
            )];
            if state.audio.is_none() {
                tasks.push(Task::perform(
                    async { td::mismatch() },
                    Message::MismatchLoaded,
                ));
            }
            if let Some(pending) = state.pitch_pending.take() {
                if state.pitch_sent != Some(pending) {
                    state.pitch_sent = Some(pending);
                    state.pitch_sent_at = Some(Instant::now());
                    tasks.push(Task::perform(
                        async move { td::set_pitch(pending) },
                        Message::AudioLoaded,
                    ));
                }
            }
            if !state.engine_loading {
                state.engine_loading = true;
                let card_id = state.audio.as_ref().and_then(|audio| audio.card_id.clone());
                tasks.push(Task::perform(
                    async move { EngineSnapshot::read(card_id.as_deref()) },
                    Message::EngineLoaded,
                ));
            }
            return Task::batch(tasks);
        }
        Message::EngineLoaded(engine) => {
            state.engine_loading = false;
            if let Some(stream) = engine.stream {
                if let Some(delay) = engine
                    .playback_delay()
                    .or_else(|| engine.status.as_ref().and_then(|status| status.fill))
                {
                    push_latency_sample(
                        &mut state.latency_playback_samples,
                        stream.rate,
                        stream.period,
                        delay,
                    );
                }
            }
            if let Some(delay) = engine.capture_delay() {
                let (rate, period) = engine
                    .stream
                    .map(|stream| (stream.rate, stream.period))
                    .unwrap_or_else(|| (engine.graph_rate(), engine.graph_quantum()));
                if rate > 0 {
                    push_latency_sample(
                        &mut state.latency_capture_samples,
                        rate,
                        period,
                        delay,
                    );
                }
            }
            state.engine = Some(engine);
            return Task::none();
        }
        Message::DiagnosticsLoaded(result) => {
            if let Ok(audio) = result {
                state.apply_diagnostics(audio.diagnostics);
            }
            return Task::none();
        }
        Message::MismatchLoaded(result) => {
            if let Ok(pending) = result {
                state.mismatch = pending;
            }
            return Task::none();
        }
        Message::MismatchAnswer(choice) => {
            return Task::perform(
                async move { td::answer_mismatch(choice) },
                Message::MismatchAnswered,
            );
        }
        Message::MismatchAnswered(result) => {
            match result {
                Ok(()) => {
                    state.mismatch = None;
                    return Task::perform(async { td::get() }, Message::AudioLoaded);
                }
                Err(error) => {
                    state.audio_error = Some(error);
                }
            }
            return Task::none();
        }
        Message::ResetDiagnostics => {
            state.diagnostics_base = state.diagnostics.clone();
            state.diagnostics_perrun_base = state.diagnostics.clone();
            return Task::none();
        }
        Message::Command(Command::Hide) => return close_all(state),
        Message::Command(Command::Toggle) => {
            if state.surfaces.is_empty() {
                return show(state, Surface::All { tab: Page::Audio });
            }
            return close_all(state);
        }
        Message::Command(command) => {
            if let Some(surface) = command.surface() {
                return show(state, surface);
            }
            return Task::none();
        }
        Message::SelectTab(id, page) => {
            if let Some(Surface::All { tab }) = state.surfaces.get_mut(&id) {
                *tab = page;
            }
            match page {
                Page::TotalControl => {
                    let key = state.unit_key();
                    state.mixer = read_mixer_prefs(&state.settings, key.as_deref());
                }
                Page::Audio => {
                    if !state.engine_loading {
                        state.engine_loading = true;
                        let card_id = state.audio.as_ref().and_then(|audio| audio.card_id.clone());
                        return Task::perform(
                            async move { EngineSnapshot::read(card_id.as_deref()) },
                            Message::EngineLoaded,
                        );
                    }
                }
                _ => {}
            }
            return Task::none();
        }
        Message::Noop => return Task::none(),
        Message::AudioRetry => {
            state.audio_error = None;
            state.engine_loading = true;
            return state.boot();
        }
        Message::AudioLoaded(result) => {
            match result {
                Ok(audio) => {
                    state.apply_diagnostics(audio.diagnostics.clone());
                    state.audio = Some(audio);
                    state.audio_error = None;
                    state.mismatch = None;
                }
                Err(error) => {
                    state.apply_diagnostics(None);
                    state.audio = None;
                    state.audio_error = Some(error);
                }
            }
            if let Some(audio) = state.audio.as_ref().filter(|audio| !audio.model.is_empty()) {
                let key = totalcontrol_core::workspace::unit_key(
                    &audio.model,
                    audio.serial.as_deref(),
                );
                state
                    .settings
                    .ensure_unit(&key, &audio.model, audio.serial.as_deref());
            }
            let key = state.unit_key();
            state.mixer = read_mixer_prefs(&state.settings, key.as_deref());
            // The unit's card id selects its own MIDI ports; without a
            // daemon the USB ports are still listed.
            refresh_devices(state);
            if !state.engine_loading {
                state.engine_loading = true;
                let card_id = state.audio.as_ref().and_then(|audio| audio.card_id.clone());
                return Task::perform(
                    async move { EngineSnapshot::read(card_id.as_deref()) },
                    Message::EngineLoaded,
                );
            }
        }
        Message::AudioField(key, value) => {
            if let Some(audio) = state.audio.as_mut() {
                match key {
                    "width" => audio.width = value as f32,
                    "pitch" => audio.pitch_percent = value as f32,
                    _ => {}
                }
            }
            if key == "pitch" {
                // Apply pitch live while dragging, throttled: a change made
                // in a dialog applies as it is made. Drag events arrive far
                // faster than the device write, so sends are coalesced to
                // one per 100 ms and the latest value is flushed by Tick;
                // the release commit sends the final value.
                let value = value as f32;
                let due = state.pitch_sent != Some(value)
                    && state
                        .pitch_sent_at
                        .is_none_or(|at| at.elapsed() >= Duration::from_millis(100));
                if due {
                    state.pitch_sent = Some(value);
                    state.pitch_sent_at = Some(Instant::now());
                    state.pitch_pending = None;
                    return Task::perform(
                        async move { td::set_pitch(value) },
                        Message::AudioLoaded,
                    );
                }
                state.pitch_pending = Some(value);
            }
        }
        Message::AudioToggle(key, value) => {
            let change = serde_json::json!({ key: value });
            apply_audio(state, change);
        }
        Message::AudioClock(source) => {
            let change = serde_json::json!({ "clock_source": source });
            apply_audio(state, change);
        }
        Message::AudioRate(rate) => {
            return Task::perform(
                async move { td::set_desired_rate(rate) },
                Message::AudioLoaded,
            );
        }
        Message::EngineQuantum(quantum) => {
            return Task::perform(
                async move { td::set_desired_quantum(quantum) },
                Message::AudioLoaded,
            );
        }
        Message::EngineSourceLock(enabled) => {
            return Task::perform(
                async move { td::set_source_rate_lock(enabled) },
                Message::AudioLoaded,
            );
        }
        Message::AudioLineRef(key, code) => {
            let change = serde_json::json!({ key: code });
            apply_audio(state, change);
        }
        Message::PitchCommitted(value) => {
            if let Some(audio) = state.audio.as_mut() {
                audio.pitch_percent = value;
            }
            state.pitch_pending = None;
            state.pitch_sent = Some(value);
            state.pitch_sent_at = Some(Instant::now());
            let change = serde_json::json!({ "pitch_percent": value });
            apply_audio(state, change);
        }
        Message::AudioApply(key) => {
            let Some(audio) = state.audio.as_ref() else {
                return Task::none();
            };
            let change = match key {
                "width" => serde_json::json!({ "width": audio.width }),
                _ => return Task::none(),
            };
            apply_audio(state, change);
        }
        Message::ControllersEnabled(on) => {
            state.settings.controllers.enabled = on;
            state.save();
        }
        Message::SelectControllerDevice(index) => state.selected_device = index,
        Message::ControllerIn(index, on) => {
            let Some(device) = state.controllers.get(index) else {
                return Task::none();
            };
            let key = state.controller_key(device);
            let entry = state.settings.controllers.devices.entry(key).or_default();
            entry.input = on;
            state.save();
        }
        Message::ControllerOut(index, on) => {
            let Some(device) = state.controllers.get(index) else {
                return Task::none();
            };
            let key = state.controller_key(device);
            let entry = state.settings.controllers.devices.entry(key).or_default();
            entry.output = on;
            state.save();
        }
        Message::ControllerProtocol(index, protocol) => {
            let Some(device) = state.controllers.get(index) else {
                return Task::none();
            };
            let key = state.controller_key(device);
            let entry = state.settings.controllers.devices.entry(key).or_default();
            entry.protocol = protocol;
            state.save();
        }
        Message::ControllerOption {
            protocol,
            key,
            value,
        } => {
            state
                .settings
                .controllers
                .values
                .entry(protocol)
                .or_default()
                .insert(key, value);
            state.save();
        }
        Message::ResetControllerKeys(protocol) => {
            state.settings.controllers.assignments.remove(&protocol);
            state.save();
        }
        Message::ControllerAssignment {
            protocol,
            control,
            action,
        } => {
            state
                .settings
                .controllers
                .assignments
                .entry(protocol)
                .or_default()
                .insert(control, action);
            state.save();
        }
        Message::OscEnabled(on) => {
            state.settings.osc_enabled = on;
            state.save();
        }
        Message::OscMode(mode) => {
            state.settings.osc_mode = mode;
            state.save();
        }
        Message::OscRecv(text) => {
            state.settings.recv_text = text;
            if let Ok(port) = state.settings.recv_text.parse::<u16>() {
                state.settings.osc_recv_port = port;
                state.save();
            }
        }
        Message::OscSend(text) => {
            state.settings.send_text = text;
            if let Ok(port) = state.settings.send_text.parse::<u16>() {
                state.settings.osc_send_port = port;
                state.save();
            }
        }
        Message::OscHost(text) => {
            state.settings.host_text = text;
            if let Ok(host) = state.settings.host_text.parse() {
                state.settings.osc_send_host = host;
                state.save();
            }
        }
        Message::SetSyncDirection(direction) => {
            if let Some(key) = state.unit_key() {
                if let Some(audio) = &state.audio {
                    state
                        .settings
                        .ensure_unit(&key, &audio.model, audio.serial.as_deref());
                }
                state.settings.set_sync_direction(&key, direction);
                state.save();
            }
        }
        Message::SetAlwaysInit(on) => {
            if let Some(key) = state.unit_key() {
                if let Some(audio) = &state.audio {
                    state
                        .settings
                        .ensure_unit(&key, &audio.model, audio.serial.as_deref());
                }
                state.settings.set_always_init_device(&key, on);
                state.save();
            }
        }
        Message::SetAudioPerformance(on) => {
            state.settings.audio_performance = on;
            state.save();
        }
        Message::SetAudioPerfMaxSleep(us) => {
            state.settings.audio_perf_max_sleep_us = us;
            state.save();
        }
        Message::OscPageLoaded(page) => {
            if let Some(page) = page {
                state.settings.apply_osc_page(&page);
            }
        }
        Message::MidiPageLoaded(page) => {
            if let Some(page) = page {
                state.settings.apply_midi_page(&page);
            }
        }
        Message::StartupPageLoaded(page) => {
            if let Some(page) = page {
                if let Some(key) = state.unit_key() {
                    state.settings.apply_startup_page(&key, &page);
                }
            }
        }
        Message::RemoteLoaded(remote) => state.remote = remote,
        Message::UsersLoaded(users) => state.users = users,
    }
    Task::none()
}

fn apply_audio(state: &mut State, change: serde_json::Value) {
    match td::set(&change) {
        Ok(audio) => {
            state.apply_diagnostics(audio.diagnostics.clone());
            state.audio = Some(audio);
            state.audio_error = None;
        }
        Err(error) => state.audio_error = Some(error),
    }
}

pub fn view(state: &State, window: window::Id) -> Element<'_, Message> {
    let Some(surface) = state.surfaces.get(&window).copied() else {
        return Space::new().into();
    };
    match surface {
        Surface::All { tab } => tabbed_view(state, window, tab),
        Surface::Single(page) => single_view(state, window, page),
    }
}

fn page_body(state: &State, page: Page) -> Element<'_, Message> {
    match page {
        Page::Audio => audio_page(state),
        Page::Osc => osc_page(state),
        Page::Midi => midi_page(state),
        Page::TotalControl => totalcontrol_page(state),
        Page::Remote => remote_page(state),
    }
}

/// The page inside a settings window: the scrollable page body, one
/// dialog-text line of space, then the Close footer. The page padding is
/// the standard dialog edge distance, so Close stands that distance from
/// the page's right and bottom edges (GUI-SPEC §16.11). The page surface
/// joins the selected tab.
fn settings_page(state: &State, window: window::Id, page: Page) -> Element<'_, Message> {
    let scale = state.scale;
    container(
        column![
            scrollable(page_body(state, page))
                .direction(scrollable::Direction::Vertical(theme::thin_scrollbar()))
                .style(theme::scrollable)
                .height(Length::Fill),
            dialog::footer_space(scale),
            dialog::footer(
                vec![dialog::action_button("Close", Message::Close(window), scale)],
                scale,
            ),
        ]
        .spacing(0)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .style(theme::tabbed_page)
    .padding(theme::DIALOG_EDGE_PAD * scale)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Compose a settings window from the template parts (GUI-SPEC §16.11):
/// the gray header band on top, the tabbed area on the dark backing, the
/// thin settings window outline around the whole tabbed area, all on the
/// dark window root. The body insets by the outline width so the outline
/// stands clear on all four sides and corners.
fn settings_window<'a>(tabbed: Element<'a, Message>, scale: f32) -> Element<'a, Message> {
    let body = column![dialog::header_band(scale), tabbed]
        .spacing(0)
        .width(Length::Fill);
    let card = container(body)
        .style(theme::settings_card)
        .padding(theme::SETTINGS_OUTLINE * scale)
        .width(Length::Fill)
        .height(Length::Fill);
    container(card)
        .style(theme::settings_root)
        .padding(theme::SPACE_XL * scale)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn single_view(state: &State, window: window::Id, page: Page) -> Element<'_, Message> {
    let scale = state.scale;
    // A single-page window shows no tab strip; the page rests directly on
    // the backing under the header band.
    let tabbed = container(settings_page(state, window, page))
        .style(theme::tabbed_backing)
        .padding(theme::SPACE_XL * scale)
        .width(Length::Fill)
        .height(Length::Fill);
    settings_window(tabbed.into(), scale)
}

fn tabbed_view(state: &State, window: window::Id, tab: Page) -> Element<'_, Message> {
    let scale = state.scale;
    let tabbed = container(
        column![tab_strip(window, tab, scale), settings_page(state, window, tab)].spacing(0),
    )
    .style(theme::tabbed_backing)
    .padding(theme::SPACE_XL * scale)
    .width(Length::Fill)
    .height(Length::Fill);
    settings_window(tabbed.into(), scale)
}

/// The tab strip.  The selected tab shares the page colour and sits directly
/// on the page, so the two read as one surface.
fn tab_strip(window: window::Id, selected: Page, scale: f32) -> Element<'static, Message> {
    let mut tabs = row![].spacing(2);
    for page in TABS {
        let label = text(page.title()).size(theme::TEXT_DIALOG * scale);
        let mut tab = button(label)
            .padding([theme::SPACE_LG * scale, theme::SPACE_XL * scale])
            .style(theme::settings_tab(page == selected));
        if page != selected {
            tab = tab.on_press(Message::SelectTab(window, page));
        }
        tabs = tabs.push(tab);
    }
    tabs = tabs.push(Space::new().width(Length::Fill));
    tabs.into()
}

fn remote_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let endpoint = state
        .remote
        .as_ref()
        .and_then(|remote| remote.endpoint.clone())
        .unwrap_or_else(totalcontrol_core::tray_config::endpoint);
    let port = if state.remote.is_some() {
        endpoint
            .rsplit_once(':')
            .map(|(_, port)| port.to_string())
            .unwrap_or_else(|| state.remote_port_text.clone())
    } else {
        state.remote_port_text.clone()
    };
    // Report only: the GUI Remote section is the editor.  This tab
    // never writes the port or the user list.
    let port_control: Element<'_, Message> = readout(port, scale);
    let endpoint = match endpoint.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host.to_string(),
        _ => endpoint,
    };
    let mut body = dialog::Body::new(scale)
        .width(Length::Fixed(360.0 * scale))
        .push(right_read_row("Our IP", endpoint, LABEL_W, scale))
        .push(
            row![
                caption("Port", true, LABEL_W, scale),
                Space::new().width(Length::Fill),
                port_control,
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        );
    if let Some(remote) = state.remote.as_ref() {
        body = body.push(right_read_row(
            "Clients",
            remote.clients.len().to_string(),
            LABEL_W,
            scale,
        ));
    }
    // Users: report only.  The GUI Remote section edits this list.
    body = body.section("USERS");
    for user in state.users.iter() {
        let name = user.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let rights_label = match user.get("rights") {
            Some(serde_json::Value::String(r)) => r.clone(),
            Some(_) => "Submix".to_string(),
            None => "full".into(),
        };
        body = body.push(
            row![
                caption(name.to_string(), true, LABEL_W, scale),
                Space::new().width(Length::Fill),
                text(rights_label).size(size),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        );
    }
    body.into_element()
}

fn totalcontrol_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let key = state.unit_key();
    let direction = key
        .as_deref()
        .map(|key| state.settings.sync_direction(key))
        .unwrap_or_default();
    let always = key
        .as_deref()
        .map(|key| state.settings.always_init_device(key))
        .unwrap_or(false);
    let uc = state
        .audio
        .as_ref()
        .is_some_and(|audio| audio.model == "Fireface UC");
    let sync_enabled = key.is_some() && !uc;

    let sync_choices = row![
        dialog::radio_choice(
            "Device → GUI",
            direction == SyncDirection::DeviceToGui,
            Message::SetSyncDirection(SyncDirection::DeviceToGui),
            sync_enabled,
            scale,
        ),
        dialog::radio_choice(
            "GUI → device",
            direction == SyncDirection::GuiToDevice,
            Message::SetSyncDirection(SyncDirection::GuiToDevice),
            sync_enabled,
            scale,
        ),
    ]
    .spacing(theme::SPACE_SM * scale)
    .align_y(iced::Alignment::Center);

    let mut body = dialog::Body::new(scale).width(Length::Fixed(560.0 * scale));
    body = body
        .section("STARTUP SYNC")
        .push(
            row![
                caption("On first connect", sync_enabled, LABEL_W, scale),
                sync_choices,
            ]
            .spacing(theme::SPACE_SM * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        )
        .push(dialog::check(
            "Always init the device with TotalControl settings",
            always,
            Message::SetAlwaysInit(!always),
            sync_enabled,
            scale,
        ));
    if uc {
        body = body.push(dialog::help(
            "Startup sync follows the unit's own settings.",
            scale,
        ));
    } else if key.is_none() {
        body = body.push(dialog::help(
            "Connect a unit or run TotalControl once to choose startup sync.",
            scale,
        ));
    }

    body = body.section("SURROUND");
    match &state.mixer {
        Some(mixer) => {
            body = body
                .push(dialog::check(
                    "Virtual 5.1 output",
                    mixer.surround_51,
                    Message::Noop,
                    false,
                    scale,
                ))
                .push(dialog::check(
                    "Virtual 7.1 output",
                    mixer.surround_71,
                    Message::Noop,
                    false,
                    scale,
                ))
                .push(dialog::help(
                    "Read-only until TotalControl owns the mixer.",
                    scale,
                ));
        }
        None => {
            body = body.push(dialog::help("No readable TotalControl workspace.", scale));
        }
    }

    let max_sleep = state.settings.audio_perf_max_sleep_us;
    body = body
        .section("AUDIO PERFORMANCE")
        .push(dialog::check(
            "Keep the audio CPUs awake while streaming",
            state.settings.audio_performance,
            Message::SetAudioPerformance(!state.settings.audio_performance),
            true,
            scale,
        ))
        .push(
            row![
                caption("Max sleep time", true, LABEL_W, scale),
                dialog::radio_choice(
                    "10 µs",
                    max_sleep == 10,
                    Message::SetAudioPerfMaxSleep(10),
                    true,
                    scale,
                ),
                dialog::radio_choice(
                    "0 µs",
                    max_sleep != 10,
                    Message::SetAudioPerfMaxSleep(0),
                    true,
                    scale,
                ),
            ]
            .spacing(theme::SPACE_SM * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        );

    body = body.section("VU METERS");
    match &state.mixer {
        Some(mixer) => {
            body = body
                .push(
                    row![
                        caption("RMS bar release", false, LABEL_W, scale),
                        Space::new().width(Length::Fill),
                        readout(
                            mixer
                                .vu_release_db_s
                                .map(|rate| format!("{rate} dB/s"))
                                .unwrap_or_else(|| "Default".into()),
                            scale,
                        ),
                    ]
                    .spacing(theme::SPACE_SM * scale)
                    .align_y(iced::Alignment::Center)
                    .into(),
                )
                .push(dialog::help(
                    "Read-only until TotalControl owns the mixer.",
                    scale,
                ));
        }
        None => {
            body = body.push(dialog::help("No readable TotalControl workspace.", scale));
        }
    }

    body.into_element()
}

fn audio_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let engine = state.engine.as_ref();
    let audio_running = engine.map(|engine| engine.audio_running()).unwrap_or(false);

    let Some(audio) = state.audio.as_ref() else {
        if let Some(mismatch) = state.mismatch.as_ref() {
            let mut panel = dialog::Body::new(scale)
                .width(Length::Fill)
                .section("STARTUP MISMATCH")
                .push(dialog::help(
                    format!("{} differs from TotalControl.", mismatch.model),
                    scale,
                ));
            for group in &mismatch.groups {
                panel = panel.push(dialog::help(group.label.clone(), scale));
                for item in &group.items {
                    panel = panel.push(dialog::help(item.clone(), scale));
                }
            }
            if let Some(error) = &mismatch.error {
                panel = panel.push(dialog::help(error.clone(), scale));
            }
            if mismatch.applying {
                panel = panel.push(dialog::help("Applying\u{2026}", scale));
            } else {
                panel = panel.push(
                    row![
                        dialog::action_button(
                            "Use device",
                            Message::MismatchAnswer("device"),
                            scale,
                        ),
                        dialog::action_button(
                            "Use TotalControl",
                            Message::MismatchAnswer("totalcontrol"),
                            scale,
                        ),
                        dialog::action_button(
                            "Always TotalControl",
                            Message::MismatchAnswer("always"),
                            scale,
                        ),
                    ]
                    .spacing(theme::SPACE_MD * scale)
                    .into(),
                );
            }
            if let Some(error) = state.audio_error.as_ref() {
                panel = panel.push(dialog::help(error.clone(), scale));
            }
            return panel.into_element();
        }
        return dialog::Body::new(scale)
            .section("DEVICE SETTINGS")
            .push(dialog::help(
                state
                    .audio_error
                    .clone()
                    .unwrap_or_else(|| "TotalControl is not running.".into()),
                scale,
            ))
            .push(row![dialog::action_button("Retry", Message::AudioRetry, scale)].into())
            .into_element();
    };

    let internal = audio.clock_source == "Internal";

    // DEVICE: the unit's own rows, copied from the TotalControl Audio Config
    // inspector.
    let mut device = dialog::Body::new(scale).section("DEVICE SETTINGS");

    // Every listbox in the left column's second stack shares one width:
    // the widest entry among them plus the chrome (GUI-SPEC §16.11.1).
    let text_size = theme::TEXT_DIALOG * scale;
    let mut stack_pick_w = 0.0f32;
    {
        let mut widen = |choices: &[String]| {
            let w = dialog::pick_width(choices, text_size);
            if w > stack_pick_w {
                stack_pick_w = w;
            }
        };
        if !audio_running {
            widen(&audio.clock_sources);
        }
        if audio.model == "Fireface UC" || audio.model == "Fireface UCX" {
            if audio.caps.optical_out {
                widen(&[String::from("ADAT"), String::from("SPDIF")]);
            }
            widen(&[String::from("Consumer"), String::from("Professional")]);
            if audio.model == "Fireface UC" {
                widen(&[
                    String::from("Lo Gain"),
                    String::from("+4 dBu"),
                    String::from("-10 dBV"),
                ]);
            }
        }
        if let Some(engine) = engine {
            if engine.quantum_editable() {
                let values = buffer_picker_values(
                    engine,
                    actual_rate(audio, Some(engine)),
                    audio.source_rate_lock,
                );
                if !values.is_empty() {
                    let labels: Vec<String> =
                        values.iter().map(|q| format!("{q} samples")).collect();
                    widen(&labels);
                }
            }
        }
    }

    // The sample-rate row is the desired/default rate. It is editable while
    // TCS can apply an idle default; a running source or an external owner
    // makes it a read-only report of the actual rate.
    let rate_editable = engine
        .map(|engine| engine.rate_editable(!internal))
        .unwrap_or(false);
    let selected_rate = audio
        .desired_rate
        .or_else(|| engine.map(|engine| engine.graph_rate()).filter(|rate| *rate > 0))
        .or(Some(audio.sample_rate).filter(|rate| *rate > 0))
        .unwrap_or(0);
    if rate_editable {
        let labels: Vec<String> = audio.sample_rates.iter().map(|r| hz_label(*r)).collect();
        let w = dialog::pick_width(&labels, text_size);
        if w > stack_pick_w {
            stack_pick_w = w;
        }
    }

    let clock_control: Element<'_, Message> = if audio_running {
        readout(audio.clock_source.clone(), scale)
    } else {
        pick_field_sized(
            pick_list(
                audio.clock_sources.clone(),
                Some(audio.clock_source.clone()),
                Message::AudioClock,
            ),
            stack_pick_w,
            scale,
        )
    };
    device = device.push(
        row![
            caption("Clock source", !audio_running, LABEL_W, scale),
            clock_control,
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .into(),
    );

    let rate_control: Element<'_, Message> = if rate_editable {
        let values = audio.sample_rates.clone();
        let labels: Vec<String> = values.iter().map(|rate| hz_label(*rate)).collect();
        let selected_label = hz_label(selected_rate);
        pick_field_sized(
            pick_list(labels, Some(selected_label), move |label: String| {
                let rate = values
                    .iter()
                    .copied()
                    .find(|rate| hz_label(*rate) == label)
                    .unwrap_or(selected_rate);
                Message::AudioRate(rate)
            }),
            stack_pick_w,
            scale,
        )
    } else {
        readout(hz_label(actual_rate(audio, engine)), scale)
    };
    device = device.push(
        row![
            caption("Rate", rate_editable, LABEL_W, scale),
            rate_control,
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .into(),
    );

    device = device.push(
        row![
            caption("Actual rate", false, LABEL_W, scale),
            readout(hz_label(actual_rate(audio, engine)), scale),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .into(),
    );

    let uc_family = audio.model == "Fireface UC" || audio.model == "Fireface UCX";
    if uc_family {
        device = device.push(device_check_row(
            "Single speed word clock",
            audio.word_clock_single_speed,
            Message::AudioToggle(
                "word_clock_single_speed",
                !audio.word_clock_single_speed,
            ),
            true,
            scale,
        ));
        if audio.caps.optical_out {
            let selected = if audio.optical_out_spdif {
                "SPDIF"
            } else {
                "ADAT"
            }
            .to_string();
            let choices = vec!["ADAT".to_string(), "SPDIF".to_string()];
            let pick = pick_field_sized(
                pick_list(choices, Some(selected), |choice: String| {
                    Message::AudioToggle("optical_out_spdif", choice == "SPDIF")
                }),
                stack_pick_w,
                scale,
            );
            device = device.push(
                row![
                    caption("Optical", true, LABEL_W, scale),
                    pick,
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
            );
        }
        let selected = if audio.spdif_professional {
            "Professional"
        } else {
            "Consumer"
        }
        .to_string();
        let choices = vec!["Consumer".to_string(), "Professional".to_string()];
        let pick = pick_field_sized(
            pick_list(choices, Some(selected), |choice: String| {
                Message::AudioToggle("spdif_professional", choice == "Professional")
            }),
            stack_pick_w,
            scale,
        );
        device = device.push(
            row![
                caption("SPDIF", true, LABEL_W, scale),
                pick,
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        );
    }

    if audio.caps.word_clock_termination {
        device = device.push(
            row![
                caption("Word clock in", true, LABEL_W, scale),
                device_check_control(
                    audio.word_clock_termination,
                    Message::AudioToggle(
                        "word_clock_termination",
                        !audio.word_clock_termination,
                    ),
                    true,
                    scale,
                ),
                text("75 Ohm termination")
                    .color(theme::text_sec())
                    .size(size),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        );
    }

    if audio.caps.pitch {
        if internal {
            // Gate the pitch write on a pitch-safe running period, as the
            // legacy GUI gates it on its re-prepare: a pitched clock landing
            // on a zero-slack period drains the ring with positive pitch.
            // While the running period is below the pitch-safe minimum for
            // its rate, the slider is inert.
            let buffer_pending = engine.and_then(|engine| engine.stream).is_some_and(
                |stream| {
                    stream.period
                        < engine
                            .map(|engine| engine.caps.pitch_safe_quantum(stream.rate))
                            .unwrap_or(0)
                },
            );
            let slider = crate::pitch_slider::pitch_slider(
                audio.pitch_percent,
                scale,
                (-5.0, 5.0),
                !buffer_pending,
                |value| Message::AudioField("pitch", value as f64),
                Message::PitchCommitted,
            );
            device = device.push(
                row![
                    caption("Pitch", !buffer_pending, LABEL_W, scale),
                    slider,
                    text(format!("{:+.1} %", audio.pitch_percent))
                        .color(theme::text_sec())
                        .size(size)
                        .width(Length::Fixed(58.0 * scale)),
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
            );
        } else {
            device = device.push(
                row![
                    caption("Pitch", false, LABEL_W, scale),
                    readout("0.0 % \u{00b7} external clock", scale),
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
            );
        }
    }

    let ref_row = |label: &'static str,
                   options: [&'static str; 3],
                   codes: [u16; 3],
                   current: u16,
                   key: &'static str|
     -> Element<'_, Message> {
        let opts: Vec<String> = options.iter().map(|option| option.to_string()).collect();
        let selected = options
            .iter()
            .zip(codes)
            .find(|(_, code)| *code == current)
            .map(|(option, _)| option.to_string())
            .unwrap_or_else(|| options[0].to_string());
        let opts_for_pick = opts.clone();
        let pick = pick_field_sized(
            pick_list(opts, Some(selected), move |label: String| {
                let index = opts_for_pick
                    .iter()
                    .position(|option| *option == label)
                    .unwrap_or(0);
                Message::AudioLineRef(key, codes[index])
            }),
            stack_pick_w,
            scale,
        );
        row![caption(label, true, LABEL_W, scale), pick]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into()
    };

    if audio.model == "Fireface UC" {
        device = device
            .push(ref_row(
                "Line In",
                ["Lo Gain", "+4 dBu", "-10 dBV"],
                [0, 1, 3],
                audio.line_in_ref.unwrap_or(0),
                "line_in_ref",
            ))
            .push(ref_row(
                "Line Out",
                ["Hi Gain", "+4 dBu", "-10 dBV"],
                [2, 3, 1],
                audio.line_out_ref.unwrap_or(2),
                "line_out_ref",
            ))
            .push(ref_row(
                "Phones",
                ["Hi Gain", "+4 dBu", "-10 dBV"],
                [1, 3, 2],
                audio.phones_ref.unwrap_or(1),
                "phones_ref",
            ));
    }

    // GLOBAL: the host-side controls the Audio Config inspector shows below
    // the device group.
    if audio.caps.protocol_features {
        let mut global_rows: Vec<Element<'_, Message>> = Vec::new();
        if audio.caps.width {
            let slider = slider(-1.0..=1.0, audio.width, move |value| {
                Message::AudioField("width", value as f64)
            })
            .step(0.01)
            .on_release(Message::AudioApply("width"))
            .style(theme::db_slider);
            global_rows.push(
                row![
                    caption("Width", true, LABEL_W, scale),
                    slider,
                    text(format!("{:+.2}", audio.width))
                        .color(theme::text_sec())
                        .size(size)
                        .width(Length::Fixed(58.0 * scale)),
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
            );
        }
        let mut flags: Vec<(&'static str, bool, &'static str)> = Vec::new();
        if audio.caps.an12 {
            flags.push(("AN 1>2", audio.an12, "an12"));
        }
        if audio.caps.input_link {
            flags.push(("Input Link", audio.input_link, "input_link"));
        }
        for pair in flags.chunks(2) {
            let mut line = row![].spacing(theme::SPACE_SM * scale);
            for &(label, active, key) in pair {
                line = line.push(
                    button(text(label).size(size))
                        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
                        .width(Length::Fill)
                        .style(theme::toggle_button(active, theme::ACCENT))
                        .on_press(Message::AudioToggle(key, !active)),
                );
            }
            if pair.len() == 1 {
                line = line.push(Space::new().width(Length::Fill));
            }
            global_rows.push(line.into());
        }
        if audio.caps.eq_for_record {
            global_rows.push(dialog::check(
                "EQ + D for record",
                audio.eq_for_record,
                Message::AudioToggle("eq_for_record", !audio.eq_for_record),
                true,
                scale,
            ));
        }
        if !global_rows.is_empty() {
            device = device.section("GLOBAL");
            for element in global_rows {
                device = device.push(element);
            }
        }
    }

    let personality = Personality::from_model(
        &audio.model,
        audio.personality.as_deref(),
        engine.map(|engine| engine.caps.is_iso()).unwrap_or(false),
    );
    let left = engine_panel(
        device,
        engine,
        audio.desired_quantum,
        audio.source_rate_lock,
        audio.pitch_percent,
        actual_rate(audio, engine),
        personality,
        mean_latency_delay(&state.latency_playback_samples),
        mean_latency_delay(&state.latency_capture_samples),
        stack_pick_w,
        scale,
    )
    .width(Length::Fixed(360.0 * scale))
    .into_element();

    let right = diagnostics_panel(dialog::Body::new(scale), state, audio, engine, scale)
        .width(Length::Fill)
        .into_element();

    row![left, rule::vertical(1), right]
        .spacing(theme::SPACE_XL * scale)
        .width(Length::Fill)
        .into()
}

/// The buffer values the Buffer picker offers at a rate. With the
/// source-rate lock on, rate following is automatic and the picker floor
/// rises to the pitch-safe minimum; with the lock off, an explicit choice
/// may go down to the stability minimum.
fn buffer_picker_values(
    engine: &EngineSnapshot,
    rate: u32,
    source_rate_lock: bool,
) -> Vec<u32> {
    let rate = rate.max(engine.graph_rate()).max(1);
    let policy = engine
        .clock
        .map(|clock| (clock.min_quantum, clock.max_quantum))
        .unwrap_or((0, 0));
    let pitch_safe = engine.caps.pitch_safe_quantum(rate);
    let policy_min = if source_rate_lock {
        policy.0.max(pitch_safe)
    } else {
        policy.0
    };
    engine.quantum_values(rate, policy_min, policy.1)
}

/// The live host audio engine, in the same shape as the Audio Config
/// inspector's AUDIO ENGINE group. It appends its section to the given
/// settings column under the §16.11 spacing law.
fn engine_panel(
    body: dialog::Body<'static>,
    engine: Option<&EngineSnapshot>,
    desired_quantum: Option<u32>,
    source_rate_lock: bool,
    pitch_percent: f32,
    rate: u32,
    personality: Option<Personality>,
    averaged_playback_delay: Option<u32>,
    averaged_capture_delay: Option<u32>,
    stack_pick_w: f32,
    scale: f32,
) -> dialog::Body<'static> {
    let row_for = |label: &'static str, value: String| {
        row![
            caption(label, false, LABEL_W, scale),
            readout(value, scale),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .into()
    };

    let Some(engine) = engine else {
        return body
            .section("AUDIO ENGINE")
            .push(dialog::help("The host audio engine is not readable.", scale));
    };

    let mut body = body.section(engine.name());
    if engine.pipewire_missing() {
        body = body.push(dialog::help(
            "PipeWire is not running: the sample rate and buffer size are set by \
             whatever opens the card.",
            scale,
        ));
        return body;
    }

    let graph_rate = engine.graph_rate();
    body = body.push(row_for("Graph rate", hz_label(graph_rate)));
    let rate = rate.max(engine.graph_rate()).max(1);
    let pitch_safe = engine.caps.pitch_safe_quantum(rate);
    let values = buffer_picker_values(engine, rate, source_rate_lock);
    let stability = engine.stability_minimum(rate);
    let desired = desired_quantum.filter(|q| *q > 0).unwrap_or_else(|| {
        // Nothing stored: the 512-frame default when the picker offers it,
        // else the pitch-safe minimum.
        if values.contains(&512) {
            512
        } else if engine.graph_quantum() > 0 {
            engine.graph_quantum()
        } else {
            pitch_safe
        }
    });
    if values.is_empty() || !engine.quantum_editable() {
        let running = engine
            .graph_quantum()
            .max(engine.stream.map(|stream| stream.period).unwrap_or(0));
        body = body.push(row_for(
            "Buffer",
            if running > 0 {
                format!("{running} samples")
            } else {
                "\u{2014}".into()
            },
        ));
    } else {
        let selected = values
            .iter()
            .copied()
            .find(|q| *q == desired)
            .or_else(|| values.iter().copied().find(|q| *q >= desired))
            .unwrap_or(values[0]);
        let labels: Vec<String> = values.iter().map(|q| format!("{q} samples")).collect();
        let choice_values = values.clone();
        let selected_label = format!("{selected} samples");
        let pick = pick_field_sized(
            pick_list(labels, Some(selected_label), move |label: String| {
                let q = choice_values
                    .iter()
                    .copied()
                    .find(|q| format!("{q} samples") == label)
                    .unwrap_or(selected);
                Message::EngineQuantum(q)
            }),
            stack_pick_w,
            scale,
        );
        body = body.push(
            row![caption("Buffer", true, LABEL_W, scale), pick]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
        );
        if pitch_percent != 0.0 && selected < pitch_safe {
            body = body.push(dialog::help(
                format!(
                    "Pitch needs {pitch_safe}+ samples at this rate; raise the buffer."
                ),
                scale,
            ));
        } else if selected < stability {
            body = body.push(dialog::help(
                format!("Audio stream can stutter below {stability} samples."),
                scale,
            ));
        }
        if let Some(stream) = engine.stream {
            if stream.period != selected {
                body = body.push(dialog::help(
                    format!(
                        "The card runs {}-frame periods; the buffer is pending.",
                        stream.period
                    ),
                    scale,
                ));
            }
        }
    }
    body = body.push(row_for(
        "Latency out",
        latency_out_value(engine, personality, graph_rate, averaged_playback_delay),
    ));
    body = body.push(row_for(
        "Latency in",
        latency_in_value(engine, personality, graph_rate, averaged_capture_delay),
    ));
    if let Some(stream) = engine.stream {
        body = body.push(row_for("Period", format!("{} frames", stream.period)));
        body = body.push(row_for("Ring buffer", format!("{} frames", stream.buffer)));
    }
    body = body.push(row_for("Source", engine.source_label()));
    if engine.source_rate() > 0 {
        body = body.push(row_for("Source rate", hz_label(engine.source_rate())));
    }
    body = body.push(source_lock_row(
        source_rate_lock,
        engine.source_lock_editable(),
        scale,
    ));
    if let Some(status) = &engine.status {
        body = body.push(row_for("State", status.state.clone()));
    }
    body
}

/// Record one delay sample, resetting the window when rate or period
/// changes. At most four samples are kept.
fn push_latency_sample(samples: &mut Vec<(u32, u32, u32)>, rate: u32, period: u32, delay: u32) {
    if samples
        .last()
        .is_some_and(|(last_rate, last_period, _)| *last_rate != rate || *last_period != period)
    {
        samples.clear();
    }
    samples.push((rate, period, delay));
    if samples.len() > 4 {
        samples.remove(0);
    }
}

/// The mean of the recent delay samples, in frames.
fn mean_latency_delay(samples: &[(u32, u32, u32)]) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let sum: u32 = samples.iter().map(|(_, _, delay)| *delay).sum();
    Some(sum / samples.len() as u32)
}

/// Latency out: the live playback host queue plus the device output half.
/// While idle the graph quantum is the host term, as the GUI spec defines.
/// The host term is the mean of the recent delay samples: a single sample
/// swings by a whole period with the fill cycle.
fn latency_out_value(
    engine: &EngineSnapshot,
    personality: Option<Personality>,
    rate: u32,
    averaged_delay: Option<u32>,
) -> String {
    if rate == 0 {
        return "\u{2014}".into();
    }
    let Some(device) = latency::device_out_or_horizon(personality, rate) else {
        return "\u{2014}".into();
    };
    let host = if engine.stream.is_some() {
        let Some(host) = averaged_delay
            .or_else(|| engine.playback_delay())
            .or_else(|| engine.status.as_ref().and_then(|status| status.fill))
        else {
            return "\u{2014}".into();
        };
        host
    } else {
        let quantum = engine.graph_quantum();
        if quantum == 0 {
            return "\u{2014}".into();
        }
        quantum
    };
    format!(
        "{:.1} ms",
        host.saturating_add(device) as f32 * 1000.0 / rate as f32
    )
}

/// Latency in: the live capture host queue plus the device input half. A rate
/// without a measured span, or a closed capture stream, is an em dash. The
/// host term is averaged like Latency out.
fn latency_in_value(
    engine: &EngineSnapshot,
    personality: Option<Personality>,
    rate: u32,
    averaged_delay: Option<u32>,
) -> String {
    if rate == 0 {
        return "\u{2014}".into();
    }
    let Some(device) = personality.and_then(|personality| latency::device_in(personality, rate))
    else {
        return "\u{2014}".into();
    };
    let Some(capture) = averaged_delay.or_else(|| engine.capture_delay()) else {
        return "\u{2014}".into();
    };
    format!(
        "{:.1} ms",
        capture.saturating_add(device) as f32 * 1000.0 / rate as f32
    )
}

/// The source-rate lock: a checkbox in front of the action, with the
/// DAW-exclusion tooltip.
fn source_lock_row(
    on: bool,
    editable: bool,
    scale: f32,
) -> Element<'static, Message> {
    let mut check = checkbox(on)
        .label("Force graph to source rate")
        .text_size(theme::TEXT_DIALOG * scale)
        .style(theme::checkbox);
    if editable {
        check = check.on_toggle(Message::EngineSourceLock);
    }
    iced::widget::tooltip(
        check,
        container(
            text("Only use this when the source is not a DAW.")
                .size(theme::TEXT_DIALOG * scale),
        )
        .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
        .style(theme::chip),
        iced::widget::tooltip::Position::Right,
    )
    .into()
}

/// The read-only device and stream facts beside the device controls. It
/// appends DEVICE INFO and DIAGNOSTICS to the given settings column under
/// the §16.11 spacing law.
fn diagnostics_panel(
    body: dialog::Body<'static>,
    state: &State,
    audio: &AudioSnapshot,
    engine: Option<&EngineSnapshot>,
    scale: f32,
) -> dialog::Body<'static> {
    let size = theme::TEXT_DIALOG * scale;
    let mut info = body.section("DEVICE INFO");
    info = info.push(right_read_row(
        "Model",
        audio.model.clone(),
        LABEL_W,
        scale,
    ));
    info = info.push(right_read_row(
        "Serial",
        audio
            .serial
            .clone()
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));
    info = info.push(right_read_row(
        "Firmware",
        audio
            .firmware
            .map(|firmware| firmware.to_string())
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));
    for (key, label) in [
        ("spdif_coax", "S/PDIF coax"),
        ("optical", "Optical"),
        ("word_clock", "Word clock"),
    ] {
        let sync = audio.input_sync.iter().find(|sync| sync.input == key);
        let value = match sync {
            Some(sync) if sync.lock => match sync.rate {
                Some(rate) => format!("Lock \u{00b7} {}", hz_label(rate)),
                None => "Lock".into(),
            },
            Some(_) => "No lock".into(),
            None => "No signal".into(),
        };
        info = info.push(right_read_row(label, value, LABEL_W, scale));
    }

    let stream = engine.and_then(|engine| engine.stream);
    let status = engine.and_then(|engine| engine.status.as_ref());
    info = info.push(right_read_row(
        "State",
        status
            .map(|status| status.state.clone())
            .unwrap_or_else(|| "No playback stream".into()),
        LABEL_W,
        scale,
    ));
    info = info.push(right_read_row(
        "Format",
        stream
            .map(|stream| stream.format.label().to_string())
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));
    info = info.push(right_read_row(
        "Channels",
        stream
            .filter(|stream| stream.channels > 0)
            .map(|stream| stream.channels.to_string())
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));

    let mut diagnostics = info.section_row(
        row![
            text("DIAGNOSTICS").color(theme::text_sec()).size(size),
            Space::new().width(Length::Fill),
            button(text("reset").size(size))
                .padding([theme::SPACE_TIGHT * scale, theme::SPACE_MD * scale])
                .style(theme::ghost_button)
                .on_press(Message::ResetDiagnostics),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .into(),
    );

    diagnostics = diagnostics.push(right_read_row(
        "Delay",
        status
            .and_then(|status| status.delay)
            .map(|delay| format!("{delay} frames"))
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));
    diagnostics = diagnostics.push(right_read_row(
        "Ring fill",
        status
            .and_then(|status| status.fill)
            .map(|fill| format!("{fill} frames"))
            .unwrap_or_else(|| "\u{2014}".into()),
        LABEL_W,
        scale,
    ));

    let now = state.diagnostics.as_ref();
    let base = state.diagnostics_base.as_ref();
    let perrun = state.diagnostics_perrun_base.as_ref();
    if now.is_some() {
        diagnostics = diagnostics.subsection("Scheduling");
        let underruns = counter_delta(now, base, "out_underruns");
        let overruns = counter_delta(now, base, "in_overruns");
        diagnostics = diagnostics.push(right_counter_row(
            "underrun / overrun",
            format!("{underruns} / {overruns}"),
            underruns + overruns,
            scale,
        ));

        diagnostics = diagnostics.subsection("This stream");
        let max_stall_ns = counter_value(now, "ring_max_stall_ns");
        let stall = stream
            .map(|_| format!("{:.1} ms", max_stall_ns as f64 / 1_000_000.0))
            .unwrap_or_else(|| "\u{2014}".into());
        let stall_bad = u64::from(max_stall_is_red(stream, max_stall_ns));
        diagnostics = diagnostics.push(right_counter_row(
            "max stall",
            stall,
            stall_bad,
            scale,
        ));
        let usb = counter_delta(now, perrun, "in_status_err")
            + counter_delta(now, perrun, "out_pkt_status");
        diagnostics = diagnostics.push(right_counter_row(
            "usb",
            usb.to_string(),
            usb,
            scale,
        ));
        let bad_in = counter_delta(now, perrun, "in_short")
            + counter_delta(now, perrun, "in_misaligned");
        let bad_out = counter_delta(now, perrun, "out_pkt_len_err")
            + counter_delta(now, perrun, "out_capacity_err");
        diagnostics = diagnostics.push(right_counter_row(
            "bad packets",
            format!("{bad_in} / {bad_out}"),
            bad_in + bad_out,
            scale,
        ));
        let feedback = counter_delta(now, perrun, "in_pos_gap")
            + counter_delta(now, perrun, "in_frames_mismatch")
            + counter_delta(now, perrun, "out_fb_ahead")
            + counter_delta(now, perrun, "out_fb_stale");
        diagnostics = diagnostics.push(right_counter_row(
            "feedback",
            feedback.to_string(),
            feedback,
            scale,
        ));

        diagnostics = diagnostics.subsection("Session");
        let recoveries = counter_delta(now, base, "recoveries");
        diagnostics = diagnostics.push(right_counter_row(
            "recover",
            recoveries.to_string(),
            recoveries,
            scale,
        ));
        let in_gaps = counter_delta(now, base, "in_gaps");
        let out_gaps = counter_delta(now, base, "out_gaps");
        diagnostics = diagnostics.push(right_counter_row(
            "gaps",
            format!("{in_gaps} / {out_gaps}"),
            in_gaps + out_gaps,
            scale,
        ));
        let mismatch = counter_delta(now, base, "rate_mismatch");
        diagnostics = diagnostics.push(right_counter_row(
            "rate mismatch",
            mismatch.to_string(),
            mismatch,
            scale,
        ));
        let pointer = counter_delta(now, base, "hw_ptr_mismatch")
            + counter_delta(now, base, "delta_zero");
        diagnostics = diagnostics.push(right_counter_row(
            "pointer",
            pointer.to_string(),
            pointer,
            scale,
        ));
        let dropped = counter_delta(now, base, "events_dropped");
        diagnostics = diagnostics.push(right_counter_row(
            "events dropped",
            dropped.to_string(),
            dropped,
            scale,
        ));
    } else {
        diagnostics = diagnostics.push(dialog::help(
            "The daemon does not publish driver diagnostics.",
            scale,
        ));
    }

    diagnostics
}

fn counter_value(diagnostics: Option<&serde_json::Value>, key: &str) -> u64 {
    diagnostics
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_u64())
        .unwrap_or(0)
}

fn counter_delta(
    now: Option<&serde_json::Value>,
    base: Option<&serde_json::Value>,
    key: &str,
) -> u64 {
    counter_value(now, key).saturating_sub(counter_value(base, key))
}

fn right_counter_row(
    label: impl Into<String>,
    value: impl Into<String>,
    bad: u64,
    scale: f32,
) -> Element<'static, Message> {
    let bad_color = Color::from_rgb8(0xe0, 0x5a, 0x5a);
    row![
        caption(label, false, LABEL_W, scale),
        Space::new().width(Length::Fill),
        text(value.into())
            .color(if bad > 0 { bad_color } else { theme::text_sec() })
            .size(theme::TEXT_DIALOG * scale),
    ]
    .spacing(theme::SPACE_MD * scale)
    .align_y(iced::Alignment::Center)
    .into()
}

/// The playable cushion of the current playback ring in nanoseconds: the
/// queued audio above the period being consumed.  `None` when no stream runs.
fn ring_cushion_ns(stream: Option<totalcontrol_core::pw_clock::CardStream>) -> Option<u64> {
    stream
        .filter(|stream| stream.rate > 0 && stream.period > 0 && stream.buffer > stream.period)
        .map(|stream| {
            (stream.buffer - stream.period) as u64 * 1_000_000_000 / stream.rate as u64
        })
}

fn max_stall_is_red(
    stream: Option<totalcontrol_core::pw_clock::CardStream>,
    max_stall_ns: u64,
) -> bool {
    ring_cushion_ns(stream).is_some_and(|cushion| max_stall_ns > cushion)
}

fn midi_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let settings = &state.settings.controllers;
    let on = settings.enabled;
    let label = |text_value: &'static str| caption(text_value, true, LABEL_W, scale);

    let none_selected = state.selected_device == usize::MAX || state.controllers.is_empty();
    let mut options: Vec<String> = vec!["None".into()];
    options.extend(state.controllers.iter().map(|d| d.display()));
    let selected = if none_selected {
        "None".to_string()
    } else {
        state
            .controllers
            .get(state.selected_device)
            .map(|d| d.display())
            .unwrap_or_else(|| "None".to_string())
    };
    let devices = state.controllers.clone();
    let selected_protocol_id: Option<String> =
        if none_selected || state.controllers.is_empty() {
            None
        } else {
            let idx = state.selected_device.min(state.controllers.len() - 1);
            let dev = &state.controllers[idx];
            let ch = settings.device(&state.controller_key(dev));
            Some(if ch.protocol.is_empty() {
                preselect_protocol(state, dev)
            } else {
                ch.protocol.clone()
            })
        };
    // Every listbox in this page's second stack shares one width
    // (§16.11.1): the widest entry among the device, protocol, option
    // and assignment listboxes, plus the chrome.
    let mut stack_pick_w = dialog::pick_width(&options, size);
    {
        let protocol_names: Vec<String> = state
            .protocols
            .iter()
            .filter(|p| p.map.is_some() && p.id() != "rme_arc_usb")
            .map(|p| p.name().to_string())
            .collect();
        stack_pick_w = stack_pick_w.max(dialog::pick_width(&protocol_names, size));
        for loaded in &state.protocols {
            if selected_protocol_id.as_deref() != Some(loaded.id()) {
                continue;
            }
            let Some(map) = &loaded.map else { continue };
            for opt in &map.options {
                if matches!(opt.form, crate::controllers::map::Form::Listbox) {
                    let labels: Vec<String> =
                        opt.choices.iter().map(|c| c.label.clone()).collect();
                    stack_pick_w = stack_pick_w.max(dialog::pick_width(&labels, size));
                }
            }
            if let Some(assignment) = &map.assignment {
                let labels: Vec<String> = assignment
                    .choices
                    .iter()
                    .map(|action| {
                        if crate::controllers::map::UNAVAILABLE_ACTIONS.contains(&action.as_str()) {
                            format!("{action} (unavailable)")
                        } else {
                            action.clone()
                        }
                    })
                    .collect();
                stack_pick_w = stack_pick_w.max(dialog::pick_width(&labels, size));
            }
        }
    }
    let device_pick = pick_field_sized(
        pick_list(options, Some(selected), move |display: String| {
            if display == "None" {
                Message::SelectControllerDevice(usize::MAX)
            } else {
                let index = devices
                    .iter()
                    .position(|device| device.display() == display)
                    .unwrap_or(0);
                Message::SelectControllerDevice(index)
            }
        }),
        stack_pick_w,
        scale,
    );

    let mut body = dialog::Body::new(scale)
        .width(Length::Fixed(560.0 * scale))
        .push(check_row(
            "Enable MIDI",
            on,
            Message::ControllersEnabled(!on),
            true,
            scale,
        ))
        .push(
            row![label("Controller"), device_pick]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center)
                .into(),
        );

    if none_selected {
        return body.into_element();
    }
    if state.controllers.is_empty() {
        return body
            .push(dialog::help("No MIDI ports found.", scale))
            .into_element();
    }
    let index = state.selected_device.min(state.controllers.len() - 1);
    let device = &state.controllers[index];
    let key = state.controller_key(device);
    let choice = settings.device(&key);

    let input = checkbox(choice.input)
        .label("MIDI In")
        .text_size(size)
        .style(theme::checkbox);
    let output = checkbox(choice.output)
        .label("MIDI Out")
        .text_size(size)
        .style(theme::checkbox);
    let (input, output) = if on {
        (
            input.on_toggle(move |_| Message::ControllerIn(index, !choice.input)),
            output.on_toggle(move |_| Message::ControllerOut(index, !choice.output)),
        )
    } else {
        (input, output)
    };
    body = body.push(
        row![input, output]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
    );

    let protocol_id = if choice.protocol.is_empty() {
        preselect_protocol(state, device)
    } else {
        choice.protocol.clone()
    };
    let protocols = &state.protocols;
    // The ARC definition never appears as a generic controller protocol.
    // It runs only through the ARC surface configuration.
    let protocol_options: Vec<String> = protocols
        .iter()
        .filter(|p| p.map.is_some() && p.id() != "rme_arc_usb")
        .map(|p| p.name().to_string())
        .collect();
    let selected_name = protocols
        .iter()
        .find(|p| p.id() == protocol_id)
        .map(|p| p.name().to_string());
    let protocol_pick = pick_field_sized(
        pick_list(protocol_options, selected_name, {
            let protocols = protocols.clone();
            move |name: String| {
                let id = protocols
                    .iter()
                    .find(|p| p.map.is_some() && p.name() == name)
                    .map(|p| p.id().to_string())
                    .unwrap_or_default();
                Message::ControllerProtocol(index, id)
            }
        }),
        stack_pick_w,
        scale,
    );
    body = body.push(
        row![label("Protocol"), protocol_pick]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
    );

    let loaded = protocols.iter().find(|p| p.id() == protocol_id);
    match loaded.filter(|p| p.map.is_some()) {
        Some(loaded) => {
            let map = loaded.map.as_ref().expect("filtered above");
            body = body.section("CONTROLLER OPTIONS");
            body = controller_options(body, state, map, &protocol_id, on, stack_pick_w);
        }
        None => {
            let reason = loaded
                .and_then(|p| p.error.as_deref())
                .unwrap_or("The definition file is missing.");
            body = body.push(dialog::help(format!("Unavailable: {reason}"), scale));
        }
    }
    body.into_element()
}

fn preselect_protocol(state: &State, device: &MidiDevice) -> String {
    if let Some(id) = crate::controllers::discover::preselect(device, &state.protocols) {
        return id.to_string();
    }
    if state
        .protocols
        .iter()
        .any(|p| p.id() == "mackie_control")
    {
        return "mackie_control".into();
    }
    state
        .protocols
        .iter()
        .find(|p| p.map.is_some() && p.id() != "rme_arc_usb")
        .map(|p| p.id().to_string())
        .unwrap_or_default()
}

/// The protocol's option rows and key assignments. They append to the
/// given settings column under the §16.11 spacing law; each option group
/// is a subsection.
fn controller_options(
    mut body: dialog::Body<'static>,
    state: &State,
    map: &ControllerMap,
    protocol_id: &str,
    midi_on: bool,
    stack_pick_w: f32,
) -> dialog::Body<'static> {
    use crate::controllers::map::Form;
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let values = state.settings.controllers.values_for(protocol_id);
    let mut last_group: Option<String> = None;
    for opt in &map.options {
        if let Some(group) = &opt.group {
            if last_group.as_deref() != Some(group.as_str()) {
                let title = match group.as_str() {
                    "mapping" => "Mapping",
                    "keys" => "Keys",
                    "encoder" => "Encoder",
                    "surface" => "Surface",
                    "feedback" => "Feedback",
                    other => other,
                };
                body = body.subsection(title.to_string());
                last_group = Some(group.clone());
            }
        }
        let required_on = opt
            .requires
            .as_deref()
            .map(|req| map.option_bool(&values, req))
            .unwrap_or(true);
        let enabled = midi_on && required_on;
        let protocol = protocol_id.to_string();
        let key = opt.key.clone();
        match opt.form {
            Form::Text => {
                body = body.push(
                    text(opt.label.clone())
                        .color(theme::text_primary())
                        .size(size)
                        .into(),
                );
            }
            Form::Checkbox => {
                let current = map.option_bool(&values, &opt.key);
                let mut cb = iced::widget::checkbox(current)
                    .label(opt.label.clone())
                    .text_size(size)
                    .style(theme::checkbox);
                if enabled {
                    let msg = Message::ControllerOption {
                        protocol,
                        key,
                        value: ControllerValue::Bool(!current),
                    };
                    cb = cb.on_toggle(move |_| msg.clone());
                }
                body = body.push(cb.into());
            }
            Form::Radio => {
                let current = map.option_choice(&values, &opt.key);
                let mut r = row![text(opt.label.clone())
                    .color(theme::text_primary())
                    .size(size)
                    .width(Length::Fixed(LABEL_W * scale))]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center);
                for choice in &opt.choices {
                    let selected = current == choice.value;
                    if enabled {
                        let msg = Message::ControllerOption {
                            protocol: protocol.clone(),
                            key: key.clone(),
                            value: ControllerValue::Choice(choice.value.clone()),
                        };
                        r = r.push(
                            radio(choice.label.clone(), true, Some(selected), move |_| {
                                msg.clone()
                            })
                            .size(16.0 * scale)
                            .text_size(size)
                            .style(theme::radio),
                        );
                    } else {
                        r = r.push(
                            text(format!(
                                "{} {}",
                                if selected { "●" } else { "○" },
                                choice.label
                            ))
                            .color(theme::disabled_text())
                            .size(size),
                        );
                    }
                }
                body = body.push(r.into());
            }
            Form::Listbox => {
                let current = map.option_choice(&values, &opt.key);
                let current_label = opt
                    .choices
                    .iter()
                    .find(|c| c.value == current)
                    .map(|c| c.label.clone());
                let choices = opt.choices.clone();
                let pick = pick_list(
                    opt.choices
                        .iter()
                        .map(|c| c.label.clone())
                        .collect::<Vec<_>>(),
                    current_label,
                    move |label: String| {
                        let value = choices
                            .iter()
                            .find(|c| c.label == label)
                            .map(|c| c.value.clone())
                            .unwrap_or_default();
                        Message::ControllerOption {
                            protocol: protocol.clone(),
                            key: key.clone(),
                            value: ControllerValue::Choice(value),
                        }
                    },
                )
                .style(theme::pick_list)
                .text_size(size)
                .width(Length::Fixed(stack_pick_w));
                body = body.push(
                    row![
                        text(opt.label.clone())
                            .color(theme::text_primary())
                            .size(size)
                            .width(Length::Fixed(LABEL_W * scale)),
                        pick,
                    ]
                    .spacing(theme::SPACE_MD * scale)
                    .align_y(iced::Alignment::Center)
                    .into(),
                );
            }
            Form::Button => {
                let mut b = button(text(opt.label.clone()).size(size))
                    .padding([theme::SPACE_SM * scale, theme::SPACE_LG * scale])
                    .style(theme::ghost_button);
                if enabled {
                    let protocol = protocol_id.to_string();
                    b = b.on_press(Message::ResetControllerKeys(protocol));
                }
                body = body.push(b.into());
            }
        }
    }

    if let Some(assignment) = &map.assignment {
        let table_on = assignment
            .enabled_by
            .as_deref()
            .map(|opt| map.option_bool(&values, opt))
            .unwrap_or(true);
        if table_on && midi_on {
            let assignments = state.settings.controllers.assignments_for(protocol_id);
            body = body.subsection("Key assignment");
            for control_id in &assignment.controls {
                let Some(control) = map.control_by_id(control_id) else {
                    continue;
                };
                let current = assignments
                    .get(control_id)
                    .cloned()
                    .unwrap_or_else(|| control.action.clone());
                let current_action = if assignment.choices.contains(&current) {
                    current.clone()
                } else {
                    "none".to_string()
                };
                let display = |action: &str| -> String {
                    if crate::controllers::map::UNAVAILABLE_ACTIONS.contains(&action) {
                        format!("{action} (unavailable)")
                    } else {
                        action.to_string()
                    }
                };
                let options: Vec<String> =
                    assignment.choices.iter().map(|a| display(a)).collect();
                let current_label = display(&current_action);
                let choices = assignment.choices.clone();
                let protocol = protocol_id.to_string();
                let control_id = control_id.clone();
                let pick = pick_list(options, Some(current_label), move |label: String| {
                    let action = choices
                        .iter()
                        .find(|a| display(a) == label)
                        .cloned()
                        .unwrap_or_else(|| "none".to_string());
                    Message::ControllerAssignment {
                        protocol: protocol.clone(),
                        control: control_id.clone(),
                        action,
                    }
                })
                .style(theme::pick_list)
                .text_size(size)
                .width(Length::Fixed(stack_pick_w));
                body = body.push(
                    row![
                        text(control.label.clone())
                            .color(theme::text_primary())
                            .size(size)
                            .width(Length::Fixed(LABEL_W * scale)),
                        pick,
                    ]
                    .spacing(theme::SPACE_MD * scale)
                    .align_y(iced::Alignment::Center)
                    .into(),
                );
            }
        }
    }
    body
}

fn osc_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let settings = &state.settings;
    let on = settings.osc_enabled;
    let protocol = settings.osc_mode;
    let host_ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            socket.local_addr()
        })
        .map(|address| address.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into());
    let host_name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_default();

    let mut recv = text_input("7001", &settings.recv_text)
        .width(Length::Fixed(70.0 * scale))
        .size(size)
        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
        .style(theme::text_input);
    let mut send = text_input("9001", &settings.send_text)
        .width(Length::Fixed(70.0 * scale))
        .size(size)
        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
        .style(theme::text_input);
    let mut host = text_input("127.0.0.1", &settings.host_text)
        .width(Length::Fixed(130.0 * scale))
        .size(size)
        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
        .style(theme::text_input);
    if on {
        recv = recv.on_input(Message::OscRecv);
        send = send.on_input(Message::OscSend);
        host = host.on_input(Message::OscHost);
    }

    dialog::Body::new(scale)
        .width(Length::Fixed(520.0 * scale))
        .push(check_row(
            "Enable OSC",
            on,
            Message::OscEnabled(!on),
            true,
            scale,
        ))
        .push(
            row![
                caption("Protocol", on, LABEL_W, scale),
                dialog::radio_choice(
                    "RME 1.96",
                    protocol == OscDialect::Classic,
                    Message::OscMode(OscDialect::Classic),
                    on,
                    scale,
                ),
                dialog::radio_choice(
                    "RME Global",
                    protocol == OscDialect::Global,
                    Message::OscMode(OscDialect::Global),
                    on,
                    scale,
                ),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        )
        .push(
            row![
                Space::new().width(Length::Fixed(LABEL_W * scale)),
                text(format!("Our IP: {host_ip} ({host_name})"))
                    .color(theme::text_sec())
                    .size(size),
            ]
            .spacing(theme::SPACE_MD * scale)
            .into(),
        )
        .push(
            row![
                caption("Input port", on, LABEL_W, scale),
                recv,
                text("Output port")
                    .color(if on { theme::text_primary() } else { theme::text_sec() })
                    .size(size),
                send,
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        )
        .push(
            row![
                caption("Remote IP", on, LABEL_W, scale),
                host,
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center)
            .into(),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::{Command, Page, Surface};

    #[test]
    fn page_names_round_trip() {
        for page in super::TABS {
            assert_eq!(Page::parse(page.id()), Some(page));
        }
        assert_eq!(Page::parse("osc-classic"), Some(Page::Osc));
        assert_eq!(Page::parse("osc-global"), Some(Page::Osc));
        assert_eq!(Page::parse("tc"), Some(Page::TotalControl));
        assert_eq!(Page::parse("unknown"), None);
    }

    #[test]
    fn the_socket_commands_parse_and_print() {
        assert_eq!(Command::parse("show all"), Some(Command::ShowAll));
        assert_eq!(
            Command::parse("show totalcontrol"),
            Some(Command::Show(Page::TotalControl))
        );
        assert_eq!(Command::parse("hide"), Some(Command::Hide));
        assert_eq!(Command::parse("toggle"), Some(Command::Toggle));
        assert_eq!(Command::parse("show"), None);
        assert_eq!(Command::Show(Page::Osc).line(), "show osc");
        assert_eq!(Command::ShowAll.line(), "show all");
        assert_eq!(Command::Toggle.line(), "toggle");
        assert_eq!(Command::Hide.line(), "hide");
    }

    #[test]
    fn the_totalcontrol_rows_read_the_last_saved_workspace() {
        let dir = std::env::temp_dir().join(format!(
            "totaldaemon-settings-workspace-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create fixture directory");
        let path = dir.join("current.tcws");
        std::fs::write(
            &path,
            r#"{"surround_51":true,"surround_71":false,"vu_release_db_s":20}"#,
        )
        .expect("write fixture");
        let mut settings = super::Settings::default();
        settings.units.insert(
            "u".into(),
            serde_json::json!({"current_workspace": path.to_string_lossy()}),
        );
        let prefs = super::read_mixer_prefs(&settings, Some("u")).expect("workspace");
        assert!(prefs.surround_51);
        assert!(!prefs.surround_71);
        assert_eq!(prefs.vu_release_db_s, Some(20));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_matching_surfaces_share_a_window() {
        assert!(Surface::All { tab: Page::Audio }
            .same_kind(Surface::All { tab: Page::Midi }));
        assert!(Surface::Single(Page::Midi).same_kind(Surface::Single(Page::Midi)));
        assert!(!Surface::Single(Page::Midi).same_kind(Surface::Single(Page::Audio)));
        assert!(!Surface::All { tab: Page::Audio }.same_kind(Surface::Single(Page::Audio)));
    }
}
