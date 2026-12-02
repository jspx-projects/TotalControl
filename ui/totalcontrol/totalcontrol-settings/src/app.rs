//! The TotalDaemon settings application.
//!
//! Each page is its own window and its own process: the tray opens one page,
//! the window stays until it is closed, and closing it ends that process.
//! Audio asks TotalDaemon for the device; the MIDI and OSC pages edit the
//! shared host settings document.

use iced::widget::{
    button, column, pick_list, radio, row, scrollable, slider, text, text_input, Space,
};
use iced::{Element, Length, Task};

use crate::controllers::discover::MidiDevice;
use crate::controllers::load::LoadedProtocol;
use crate::controllers::map::ControllerMap;
use crate::dialog;
use crate::model::{ControllerValue, OscDialect, Settings};
use crate::td::{self, AudioSnapshot};
use crate::theme;

/// Which settings dialog the tray asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Audio,
    Midi,
    OscClassic,
    OscGlobal,
}

impl Page {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "audio" => Some(Self::Audio),
            "midi" => Some(Self::Midi),
            "osc-classic" | "osc" => Some(Self::OscClassic),
            "osc-global" => Some(Self::OscGlobal),
            _ => None,
        }
    }

    /// The stable page name used by the single-window claim.
    pub fn key(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Midi => "midi",
            Self::OscClassic => "osc-classic",
            Self::OscGlobal => "osc-global",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Audio => "Audio Config",
            Self::Midi => "MIDI",
            Self::OscClassic => "OSC — RME 1.96",
            Self::OscGlobal => "OSC — RME Global",
        }
    }

    fn size(self) -> (f32, f32) {
        match self {
            Self::Audio => (420.0, 560.0),
            Self::Midi => (560.0, 720.0),
            Self::OscClassic | Self::OscGlobal => (480.0, 420.0),
        }
    }

    fn dialect(self) -> Option<OscDialect> {
        match self {
            Self::OscClassic => Some(OscDialect::Classic),
            Self::OscGlobal => Some(OscDialect::Global),
            _ => None,
        }
    }
}

pub struct State {
    page: Page,
    settings: Settings,
    audio: Option<AudioSnapshot>,
    audio_error: Option<String>,
    controllers: Vec<MidiDevice>,
    protocols: Vec<LoadedProtocol>,
    selected_device: usize,
    scale: f32,
}

#[derive(Debug, Clone)]
pub enum Message {
    Close,
    AudioRetry,
    AudioLoaded(Result<AudioSnapshot, String>),
    AudioField(&'static str, f64),
    AudioToggle(&'static str, bool),
    AudioClock(String),
    AudioRate(u32),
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
    OscRecv(String),
    OscSend(String),
    OscHost(String),
}

impl State {
    fn new(page: Page) -> Self {
        let settings = Settings::load();
        // A page edits the surface it is named for; the stored mode changes
        // when the user changes a value on that page, not by opening it.
        let _ = page.dialect();
        Self {
            page,
            settings,
            audio: None,
            audio_error: None,
            controllers: Vec::new(),
            protocols: Vec::new(),
            selected_device: 0,
            scale: 1.0,
        }
    }

    fn boot(&self) -> Task<Message> {
        Task::perform(
            async { td::get() },
            Message::AudioLoaded,
        )
    }

    fn save(&mut self) {
        if let Err(error) = self.settings.save() {
            eprintln!("cannot save TotalDaemon settings: {error}");
        }
    }

    fn controller_key(&self, device: &MidiDevice) -> String {
        let card_id = self.audio.as_ref().and_then(|a| a.card_id.clone());
        match card_id {
            Some(card_id) if device.card_id == card_id => format!("device:{}", device.midi),
            _ => device.key(),
        }
    }
}

pub fn run(page: Page) -> iced::Result {
    let (width, height) = page.size();
    iced::application(
        move || {
            let state = State::new(page);
            let task = state.boot();
            (state, task)
        },
        update,
        view,
    )
    .title("TotalDaemon Settings")
    .theme(|_: &State| iced::Theme::Dark)
    .antialiasing(false)
    .window(iced::window::Settings {
        size: iced::Size::new(width, height),
        min_size: Some(iced::Size::new(340.0, 240.0)),
        ..Default::default()
    })
    .run()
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
        Message::Close => return iced::exit(),
        Message::AudioRetry => {
            state.audio_error = None;
            return state.boot();
        }
        Message::AudioLoaded(result) => {
            match result {
                Ok(audio) => {
                    state.audio = Some(audio);
                    state.audio_error = None;
                }
                Err(error) => {
                    state.audio = None;
                    state.audio_error = Some(error);
                }
            }
            // The unit's card id selects its own MIDI ports; without a
            // daemon the USB ports are still listed.
            refresh_devices(state);
        }
        Message::AudioField(key, value) => {
            if let Some(audio) = state.audio.as_mut() {
                match key {
                    "width" => audio.width = value as f32,
                    "pitch" => audio.pitch_percent = value as f32,
                    _ => {}
                }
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
            let change = serde_json::json!({ "sample_rate": rate });
            apply_audio(state, change);
        }
        Message::AudioApply(key) => {
            let Some(audio) = state.audio.as_ref() else {
                return Task::none();
            };
            let change = match key {
                "width" => serde_json::json!({ "width": audio.width }),
                "pitch" => serde_json::json!({ "pitch_percent": audio.pitch_percent }),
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
            state.save_for_page();
        }
        Message::OscRecv(text) => {
            state.settings.recv_text = text;
            if let Ok(port) = state.settings.recv_text.parse::<u16>() {
                state.settings.osc_recv_port = port;
                state.save_for_page();
            }
        }
        Message::OscSend(text) => {
            state.settings.send_text = text;
            if let Ok(port) = state.settings.send_text.parse::<u16>() {
                state.settings.osc_send_port = port;
                state.save_for_page();
            }
        }
        Message::OscHost(text) => {
            state.settings.host_text = text;
            if let Ok(host) = state.settings.host_text.parse() {
                state.settings.osc_send_host = host;
                state.save_for_page();
            }
        }
    }
    Task::none()
}

impl State {
    /// OSC changes name the protocol the page configures.
    fn save_for_page(&mut self) {
        if let Some(dialect) = self.page.dialect() {
            self.settings.osc_mode = dialect;
        }
        self.save();
    }
}

fn apply_audio(state: &mut State, change: serde_json::Value) {
    match td::set(&change) {
        Ok(audio) => {
            state.audio = Some(audio);
            state.audio_error = None;
        }
        Err(error) => state.audio_error = Some(error),
    }
}

pub fn view(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let body: Element<'_, Message> = match state.page {
        Page::Audio => audio_page(state),
        Page::Midi => midi_page(state),
        Page::OscClassic | Page::OscGlobal => osc_page(state),
    };
    let content = column![
        text(state.page.title())
            .color(theme::text_primary())
            .size(theme::TEXT_DIALOG * scale + 2.0),
        scrollable(body)
            .direction(scrollable::Direction::Vertical(theme::thin_scrollbar()))
            .style(theme::scrollable),
        dialog::footer(
            vec![dialog::action_button("Close", Message::Close, scale)],
            scale,
        ),
    ]
    .spacing(theme::SPACE_LG * scale)
    .padding(theme::SPACE_XL * scale)
    .width(Length::Fill)
    .height(Length::Fill);

    iced::widget::container(content)
        .style(theme::dialog)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn audio_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let Some(audio) = state.audio.as_ref() else {
        return column![
            dialog::section("DAEMON", scale),
            dialog::help(
                state
                    .audio_error
                    .clone()
                    .unwrap_or_else(|| "TotalDaemon is not running.".into()),
                scale,
            ),
            row![dialog::action_button("Retry", Message::AudioRetry, scale)],
        ]
        .spacing(theme::SPACE_MD * scale)
        .into();
    };

    let value = |text_value: &str| {
        text(text_value.to_string())
            .color(theme::text_primary())
            .size(size)
    };
    let caption = |label: &str| dialog::caption(label.to_string(), scale);

    let mut device = column![
        dialog::section("DEVICE", scale),
        row![caption("Model"), Space::new().width(Length::Fill), value(&audio.model)],
        row![
            caption("Serial"),
            Space::new().width(Length::Fill),
            value(audio.serial.as_deref().unwrap_or("—"))
        ],
        row![
            caption("Firmware"),
            Space::new().width(Length::Fill),
            value(
                &audio
                    .firmware
                    .map(|f| f.to_string())
                    .unwrap_or_else(|| "—".into())
            )
        ],
        row![
            caption("Clock source"),
            pick_list(
                audio.clock_sources.clone(),
                Some(audio.clock_source.clone()),
                Message::AudioClock,
            )
            .style(theme::pick_list)
            .text_size(size)
            .width(Length::Fill),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center),
        row![
            caption("Sample rate"),
            pick_list(
                audio
                    .sample_rates
                    .iter()
                    .map(|rate| rate.to_string())
                    .collect::<Vec<_>>(),
                Some(audio.sample_rate.to_string()),
                |rate: String| Message::AudioRate(rate.parse().unwrap_or(audio.sample_rate)),
            )
            .style(theme::pick_list)
            .text_size(size)
            .width(Length::Fill),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(theme::SPACE_MD * scale)
    .width(Length::Fill);

    if let Some(current) = audio.current_rate {
        device = device.push(
            row![
                caption("Current rate"),
                Space::new().width(Length::Fill),
                value(&format!("{} Hz", current))
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
        );
    }
    if audio.caps.protocol_features {
        device = device.push(dialog::check(
            "Single speed word clock",
            audio.word_clock_single_speed,
            Message::AudioToggle(
                "word_clock_single_speed",
                !audio.word_clock_single_speed,
            ),
            true,
            scale,
        ));
        device = device.push(
            row![
                caption("Optical"),
                pick_list(
                    vec!["ADAT".to_string(), "SPDIF".to_string()],
                    Some(if audio.optical_out_spdif {
                        "SPDIF".to_string()
                    } else {
                        "ADAT".to_string()
                    }),
                    |choice: String| Message::AudioToggle(
                        "optical_out_spdif",
                        choice == "SPDIF"
                    ),
                )
                .style(theme::pick_list)
                .text_size(size)
                .width(Length::Fill),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
        );
        device = device.push(
            row![
                caption("SPDIF"),
                pick_list(
                    vec!["Consumer".to_string(), "Professional".to_string()],
                    Some(if audio.spdif_professional {
                        "Professional".to_string()
                    } else {
                        "Consumer".to_string()
                    }),
                    |choice: String| Message::AudioToggle(
                        "spdif_professional",
                        choice == "Professional"
                    ),
                )
                .style(theme::pick_list)
                .text_size(size)
                .width(Length::Fill),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
        );
    }
    if audio.caps.word_clock_termination {
        device = device.push(
            row![
                dialog::check(
                    "Word clock in",
                    audio.word_clock_termination,
                    Message::AudioToggle(
                        "word_clock_termination",
                        !audio.word_clock_termination
                    ),
                    true,
                    scale,
                ),
                text("75 Ohm termination")
                    .color(theme::text_sec())
                    .size(size),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
        );
    }
    if audio.caps.pitch {
        device = device.push(
            row![
                caption("Pitch"),
                slider(-5.0..=5.0, audio.pitch_percent, move |v| Message::AudioField(
                    "pitch", v as f64
                ))
                .step(0.1)
                .on_release(Message::AudioApply("pitch")),
                text(format!("{:+.1} %", audio.pitch_percent))
                    .color(theme::text_sec())
                    .size(size),
            ]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
        );
    }

    if !audio.input_sync.is_empty() {
        let mut status = column![dialog::section("INPUT STATUS", scale)]
            .spacing(theme::SPACE_SM * scale)
            .width(Length::Fill);
        for sync in &audio.input_sync {
            let name = match sync.input.as_str() {
                "spdif_coax" => "S/PDIF coax",
                "optical" => "Optical",
                "word_clock" => "Word clock",
                other => other,
            };
            let state_text = if sync.lock {
                match sync.rate {
                    Some(rate) => format!("Lock · {rate} Hz"),
                    None => "Lock".to_string(),
                }
            } else {
                "No lock".to_string()
            };
            status = status.push(
                row![
                    caption(name),
                    Space::new().width(Length::Fill),
                    value(&state_text)
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center),
            );
        }
        device = device.push(status);
    }

    let mut body = column![device].spacing(theme::SPACE_LG * scale);
    if audio.caps.protocol_features {
        let mut global = column![dialog::section("GLOBAL", scale)]
            .spacing(theme::SPACE_SM * scale)
            .width(Length::Fill);
        let mut global_rows = 0;
        if audio.caps.width {
            global_rows += 1;
            global = global.push(
                row![
                    caption("Width"),
                    slider(-1.0..=1.0, audio.width, move |v| Message::AudioField(
                        "width", v as f64
                    ))
                    .step(0.01)
                    .on_release(Message::AudioApply("width")),
                    text(format!("{:+.2}", audio.width))
                        .color(theme::text_sec())
                        .size(size),
                ]
                .spacing(theme::SPACE_MD * scale)
                .align_y(iced::Alignment::Center),
            );
        }
        let mut flags: Vec<(&'static str, bool, &'static str)> = Vec::new();
        if audio.caps.an12 {
            flags.push(("AN 1>2", audio.an12, "an12"));
        }
        if audio.caps.input_link {
            flags.push(("Input Link", audio.input_link, "input_link"));
        }
        if audio.caps.eq_for_record {
            flags.push(("EQ + D for record", audio.eq_for_record, "eq_for_record"));
        }
        if audio.caps.optical_out {
            flags.push(("Opt Out: SPDIF", audio.optical_out_spdif, "optical_out_spdif"));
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
            global = global.push(line);
            global_rows += 1;
        }
        if global_rows > 0 {
            body = body.push(global);
        }
    }
    body.into()
}

fn midi_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let settings = &state.settings.controllers;
    let on = settings.enabled;
    let label = |text_value: &str| {
        text(text_value.to_string())
            .color(theme::text_primary())
            .size(size)
    };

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
    let device_pick = pick_list(options, Some(selected), move |display: String| {
        if display == "None" {
            Message::SelectControllerDevice(usize::MAX)
        } else {
            let index = devices
                .iter()
                .position(|device| device.display() == display)
                .unwrap_or(0);
            Message::SelectControllerDevice(index)
        }
    })
    .style(theme::pick_list)
    .text_size(size)
    .width(Length::Fill);

    let mut body = column![
        dialog::section("MIDI", scale),
        dialog::check(
            "Enable",
            on,
            Message::ControllersEnabled(!on),
            true,
            scale
        ),
        row![label("Controller"), device_pick]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
    ]
    .spacing(theme::SPACE_MD * scale)
    .width(Length::Fill);

    if none_selected {
        return body.into();
    }
    if state.controllers.is_empty() {
        return body.push(dialog::help("No MIDI ports found.", scale)).into();
    }
    let index = state.selected_device.min(state.controllers.len() - 1);
    let device = &state.controllers[index];
    let key = state.controller_key(device);
    let choice = settings.device(&key);

    let input = iced::widget::checkbox(choice.input)
        .label("MIDI In")
        .text_size(size)
        .style(theme::checkbox);
    let output = iced::widget::checkbox(choice.output)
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
            .align_y(iced::Alignment::Center),
    );

    let protocol_id = if choice.protocol.is_empty() {
        preselect_protocol(state, device)
    } else {
        choice.protocol.clone()
    };
    let protocols = &state.protocols;
    let protocol_options: Vec<String> = protocols
        .iter()
        .filter(|p| p.map.is_some())
        .map(|p| p.name().to_string())
        .collect();
    let selected_name = protocols
        .iter()
        .find(|p| p.id() == protocol_id)
        .map(|p| p.name().to_string());
    let protocol_pick = pick_list(protocol_options, selected_name, {
        let protocols = protocols.clone();
        move |name: String| {
            let id = protocols
                .iter()
                .find(|p| p.map.is_some() && p.name() == name)
                .map(|p| p.id().to_string())
                .unwrap_or_default();
            Message::ControllerProtocol(index, id)
        }
    })
    .style(theme::pick_list)
    .text_size(size)
    .width(Length::Fill);
    body = body.push(
        row![label("Protocol"), protocol_pick]
            .spacing(theme::SPACE_MD * scale)
            .align_y(iced::Alignment::Center),
    );

    let loaded = protocols.iter().find(|p| p.id() == protocol_id);
    match loaded.filter(|p| p.map.is_some()) {
        Some(loaded) => {
            let map = loaded.map.as_ref().expect("filtered above");
            body = body.push(
                text(format!(
                    "{} · v{} · {}",
                    loaded.file_name, map.version, loaded.path
                ))
                .color(theme::text_sec())
                .size(size),
            );
            body = body.push(controller_options(state, map, &protocol_id, on));
        }
        None => {
            let reason = loaded
                .and_then(|p| p.error.as_deref())
                .unwrap_or("The definition file is missing.");
            body = body.push(
                text(format!("Unavailable: {reason}"))
                    .color(theme::text_sec())
                    .size(size),
            );
        }
    }
    body.into()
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
        .find(|p| p.map.is_some())
        .map(|p| p.id().to_string())
        .unwrap_or_default()
}

fn controller_options(
    state: &State,
    map: &ControllerMap,
    protocol_id: &str,
    midi_on: bool,
) -> Element<'static, Message> {
    use crate::controllers::map::Form;
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let values = state.settings.controllers.values_for(protocol_id);
    let mut area = column![].spacing(theme::SPACE_SM * scale).width(Length::Fill);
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
                area = area.push(text(title.to_string()).color(theme::text_sec()).size(size));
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
                area = area.push(text(opt.label.clone()).color(theme::text_primary()).size(size));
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
                area = area.push(cb);
            }
            Form::Radio => {
                let current = map.option_choice(&values, &opt.key);
                let mut r = row![text(opt.label.clone())
                    .color(theme::text_primary())
                    .size(size)
                    .width(Length::Fixed(140.0 * scale))]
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
                area = area.push(r);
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
                .text_size(size);
                area = area.push(
                    row![
                        text(opt.label.clone())
                            .color(theme::text_primary())
                            .size(size)
                            .width(Length::Fixed(140.0 * scale)),
                        pick,
                    ]
                    .spacing(theme::SPACE_MD * scale)
                    .align_y(iced::Alignment::Center),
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
                area = area.push(b);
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
            area = area.push(text("Key assignment").color(theme::text_sec()).size(size));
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
                .text_size(size);
                area = area.push(
                    row![
                        text(control.label.clone())
                            .color(theme::text_primary())
                            .size(size)
                            .width(Length::Fixed(180.0 * scale)),
                        pick,
                    ]
                    .spacing(theme::SPACE_MD * scale)
                    .align_y(iced::Alignment::Center),
                );
            }
        }
    }
    area.into()
}

fn osc_page(state: &State) -> Element<'_, Message> {
    let scale = state.scale;
    let size = theme::TEXT_DIALOG * scale;
    let settings = &state.settings;
    let on = settings.osc_enabled;
    let dialect = state.page.dialect().unwrap_or(settings.osc_mode);
    let protocol = match dialect {
        OscDialect::Classic => "RME 1.96",
        OscDialect::Global => "RME Global",
    };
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
        .width(Length::Fixed(80.0 * scale))
        .size(size);
    let mut send = text_input("9001", &settings.send_text)
        .width(Length::Fixed(80.0 * scale))
        .size(size);
    let mut host = text_input("127.0.0.1", &settings.host_text)
        .width(Length::Fixed(150.0 * scale))
        .size(size);
    if on {
        recv = recv.on_input(Message::OscRecv);
        send = send.on_input(Message::OscSend);
        host = host.on_input(Message::OscHost);
    }

    column![
        dialog::section("OSC", scale),
        dialog::check("Enable", on, Message::OscEnabled(!on), true, scale),
        row![
            text("Protocol").color(theme::text_primary()).size(size),
            text(protocol).color(theme::text_sec()).size(size),
        ]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center),
        text(format!("This host: {host_ip} ({host_name})"))
            .color(theme::text_sec())
            .size(size),
        row![
            text("Input port").color(theme::text_primary()).size(size),
            recv,
            text("Output port").color(theme::text_primary()).size(size),
            send,
        ]
        .spacing(theme::SPACE_SM * scale)
        .align_y(iced::Alignment::Center),
        row![
            text("Remote controller IP")
                .color(theme::text_primary())
                .size(size),
            host,
        ]
        .spacing(theme::SPACE_SM * scale)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(theme::SPACE_MD * scale)
    .width(Length::Fill)
    .into()
}
