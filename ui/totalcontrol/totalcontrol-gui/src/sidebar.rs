//! The right-hand "control strip" sidebar — TotalMix's own device chip,
//! Undo/Redo, the global M/S/F row, Options, Snapshots, Groups and Mixer
//! Layout panels.
//!
//! Everything here is wired to real behavior. It used to carry visual
//! skeleton copied from a TotalMix screenshot before its semantics were
//! known ("FX show %", the `F` button, most Options rows, the layout
//! panel's "all/submix"); on 2026-10-20 each was checked against RME's
//! Control Strip documentation, this app and the kernel driver, and either
//! made real (`F`, "2 rows", `DIM`) or removed.
//!
//! Visual weight is deliberate, not incidental. Every control in this
//! column is the same 210px wide, so the only things telling the eye what
//! is structure, what is content and what is merely available are
//! contrast and spacing. The rules this file follows, in one place:
//!
//! * The device chip is the anchor: the only boxed, `TEXT_MD` element.
//! * Panel headers carry the structure — accent tick + uppercase label +
//!   trailing rule, the vocabulary `app.rs::section_header` already uses
//!   in the mixer. Panel content shares the column's left and right
//!   border; the header alone carries the structure.
//! * Full-strength `ACCENT` is reserved for things that are actually on
//!   (`theme::toggle_button`: the M/S pair, a group link). "Which side a
//!   switch points at" and "which slot is selected" use the dim
//!   graphite thumb instead (`theme::segment_button`, and
//!   `theme::segment_cell` inside a joined `segmented_row`), so a
//!   position no longer reads as a state.
//! * Secondary actions (undo/redo, "store", the collapse toggle) are flat
//!   text (`theme::ghost_button`) instead of more boxes.
//! * Rows inside a panel are `SPACE_TIGHT` apart, panels are twice that
//!   (see `panel`), and the whole column is one scrollable strip.

use std::time::Instant;

use iced::widget::{button, checkbox, column, container, mouse_area, row, text};
use iced::{Color, Element, Length};

use totalcontrol_core::{ChannelId, RmeDevice};

use crate::app::{Message, SettingsTab, TotalControl};
use crate::theme;
use crate::widgets::strip::{
    centered_label_auto, centered_label_fixed, centered_label_wide, centered_master_label,
};

/// The sidebar's fixed logical width at scale 1. It is not
/// user-resizable: Ctrl+wheel over the sidebar zooms it independently
/// instead. Wide enough for the longest Options labels without
/// wrapping; every control in it is `Fill`. The panel content shares
/// the column's left and right border (`SPACE_MD`), so the width is
/// the content width plus those two borders alone.
pub const DEFAULT_WIDTH: f32 = 162.0;
/// Width of the collapsed rail: the panel toggle plus its padding, so
/// collapsing reclaims most of the width for the mixer while the button
/// that brings the column back stays exactly where it was.
pub const COLLAPSED_WIDTH: f32 = 34.0;
/// The panel toggle's hit box, at scale 1 — the same in both states, so
/// the button never moves when it is pressed.
const TOGGLE_W: f32 = 30.0;
const TOGGLE_H: f32 = 25.0;

/// Width of the Options panel's caption column: the longest caption
/// ("routing", about 35 px at the panel label size) plus a small
/// margin, leaving the rest of the column width to the segmented
/// buttons.
const OPTIONS_LABEL_W: f32 = 40.0;

/// Which sidebar panel a `Message::ToggleSidebarPanel` collapses/expands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Panel {
    Options,
    Snapshots,
    Groups,
    Layout,
}

impl Panel {
    /// Every panel, in column order.
    pub const ALL: [Panel; 4] = [Panel::Options, Panel::Snapshots, Panel::Groups, Panel::Layout];

    /// Index into the measured-body-height table (`TotalControl`'s
    /// `panel_heights`), which indexes the same way.
    pub fn index(self) -> usize {
        match self {
            Panel::Options => 0,
            Panel::Snapshots => 1,
            Panel::Groups => 2,
            Panel::Layout => 3,
        }
    }
}

/// Which of a group's three independent links (`GroupLinkToggle`
/// flips) a click on one of its `M1`/`S1`/`1`-style cells targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupLink {
    Mute,
    Solo,
    Fader,
}

/// One of the 4 storage places, one row per kind: `M<i>` mute, `S<i>`
/// solo and `<i>` fader are three independent memberships that share
/// only the slot index. Each kind carries its own member list and its
/// own link flag, mirroring the served group store (bits 1..4 mute,
/// 7..10 solo, 12..15 fader in every cell mask). A legacy workspace
/// that stored one shared `members` list loads it as the mute list.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Group {
    #[serde(alias = "members")]
    pub mute_members: Vec<ChannelId>,
    pub solo_members: Vec<ChannelId>,
    pub fader_members: Vec<ChannelId>,
    pub mute_linked: bool,
    pub solo_linked: bool,
    pub fader_linked: bool,
}

impl Group {
    /// The membership list of one kind.
    pub fn members(&self, link: GroupLink) -> &Vec<ChannelId> {
        match link {
            GroupLink::Mute => &self.mute_members,
            GroupLink::Solo => &self.solo_members,
            GroupLink::Fader => &self.fader_members,
        }
    }

    /// The membership list of one kind, mutably.
    pub fn members_mut(&mut self, link: GroupLink) -> &mut Vec<ChannelId> {
        match link {
            GroupLink::Mute => &mut self.mute_members,
            GroupLink::Solo => &mut self.solo_members,
            GroupLink::Fader => &mut self.fader_members,
        }
    }

    /// Whether this place's link of `link` kind is engaged.
    pub fn linked(&self, link: GroupLink) -> bool {
        match link {
            GroupLink::Mute => self.mute_linked,
            GroupLink::Solo => self.solo_linked,
            GroupLink::Fader => self.fader_linked,
        }
    }
}

/// Which sidebar panels are expanded — every panel defaults open,
/// matching the reference.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct PanelsOpen {
    pub options: bool,
    pub snapshots: bool,
    pub groups: bool,
    pub layout: bool,
}

impl Default for PanelsOpen {
    fn default() -> Self {
        Self {
            options: true,
            snapshots: true,
            groups: true,
            layout: true,
        }
    }
}

impl PanelsOpen {
    pub fn is_open(&self, panel: Panel) -> bool {
        match panel {
            Panel::Options => self.options,
            Panel::Snapshots => self.snapshots,
            Panel::Groups => self.groups,
            Panel::Layout => self.layout,
        }
    }

    pub fn toggle(&mut self, panel: Panel) {
        let slot = match panel {
            Panel::Options => &mut self.options,
            Panel::Snapshots => &mut self.snapshots,
            Panel::Groups => &mut self.groups,
            Panel::Layout => &mut self.layout,
        };
        *slot = !*slot;
    }
}

/// The fold control: the "toggle sidebar" icon
/// (`widgets::panel_icon`) in a fixed foot row at the bottom-right
/// when open (below the scrolling panels, beside the last one) and
/// at the bottom of the rail when collapsed — the same corner in
/// both states, so the button that hides the strip and the button
/// that brings it back sit in one place (GUI spec §1). It replaced
/// a capsule tab that hung over the mixer/sidebar boundary as an
/// overlay: findable, but it belonged to neither side and read as a
/// scrollbar fragment.
fn panel_toggle(open: bool, scale: f32) -> Element<'static, Message> {
    let toggle = button(
        iced::widget::canvas(crate::widgets::panel_icon::PanelIcon {
            color: theme::text_sec(),
            open,
            scale,
        })
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .padding(0)
    .width(Length::Fixed(TOGGLE_W * scale))
    .height(Length::Fixed(TOGGLE_H * scale))
    .style(theme::ghost_button)
    .on_press(Message::ToggleSidebar);
    iced::widget::tooltip(
        toggle,
        container(
            text(if open { "Hide panel" } else { "Show panel" })
                .size(theme::TEXT_DIALOG * scale),
        )
        .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
        .style(theme::chip),
        iced::widget::tooltip::Position::Left,
    )
    .into()
}

/// The 1px line on the panel's inner edge, in both states.
fn edge_line(scale: f32) -> Element<'static, Message> {
    container(
        iced::widget::Space::new()
            .width(Length::Fixed(scale.max(1.0)))
            .height(Length::Fill),
    )
    .style(|_theme: &iced::Theme| container::Style {
        background: Some(iced::Background::Color(theme::border())),
        ..container::Style::default()
    })
    .into()
}

/// Top-level entry point — one scrollable column, filling the window's
/// full height alongside the main content (see `app.rs::view`). Its
/// width is fixed (`DEFAULT_WIDTH`); Ctrl+wheel over it zooms it
/// independently of the mixer scale. Collapsible:
/// `state.sidebar_open == false` renders just `COLLAPSED_WIDTH` of rail
/// with an expand button, reclaiming the rest of the width for the mixer —
/// the whole point being asked for ("rabattable"), not just a visual
/// nicety.
/// The sidebar face: the same colour as an unfocused output strip's
/// card (`theme::surface()`), a little darker than an input row.
fn sidebar_bg(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(theme::surface())),
        text_color: Some(theme::text_primary()),
        ..container::Style::default()
    }
}

pub fn sidebar(state: &TotalControl) -> Element<'_, Message> {
    // Independent of the mixer scale (`app::sidebar_scale`): only
    // Ctrl+wheel over this column changes it, never a window resize.
    let scale = crate::app::sidebar_scale(state);

    // Hide/show slides: while the width animation settles, the open
    // column renders at the animated width (sliding out on hide,
    // sliding in on show).  The collapsed rail appears only once a
    // close has settled; `sidebar_open` already names the target.
    let now = Instant::now();
    let anim_w = state
        .sidebar_anim
        .filter(|a| a.is_settling(now))
        .map(|a| a.at(now));

    // Collapsed, the rail is exactly the tab plus its own padding — the
    // one control that brings the column back *is* the whole rail, and
    // the toggle sits at its bottom, the same corner as in the open
    // panel's foot row.
    if !state.sidebar_open && anim_w.is_none() {
        // The rail keeps the device's status dot at its top, so a
        // card that drops out is still visible with the panel folded.
        // The fold toggle itself sits at the rail's bottom — the
        // same bottom-right corner it occupies in the open panel's
        // foot row, so showing and hiding are one gesture in one
        // place (GUI spec §1).
        let (status_color, _) = device_state(state);
        let rail = column![
            text("●").size(theme::TEXT_XS * scale).color(status_color),
            // The device card is folded away with the panel; its settings
            // stay one click off.
            hint(
                button(centered_label_fixed("\u{2699}", 15.0 * scale))
                    .padding(0)
                    .width(Length::Fixed(TOGGLE_W * scale))
                    .height(Length::Fixed(TOGGLE_H * scale))
                    .style(theme::phantom_button(state.settings_on(SettingsTab::Audio)))
                    .on_press(Message::ToggleSettingsWindow(SettingsTab::Audio)),
                "Settings",
                scale,
            ),
            iced::widget::Space::new().height(Length::Fill),
            panel_toggle(false, scale),
        ]
        .spacing(theme::SPACE_LG * scale)
        .padding(iced::Padding {
            top: (theme::TOP_BAR_H - TOGGLE_H) / 2.0 * scale,
            bottom: theme::SPACE_MD * scale,
            ..iced::Padding::ZERO
        })
        .align_x(iced::Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill);
        // The whole rail is the way back: one click anywhere on it opens
        // the panel, not just on the 26px button at its top. The button
        // captures its own press, so a click on it is not counted twice.
        return mouse_area(
            container(row![edge_line(scale), rail])
                .width(Length::Fixed(COLLAPSED_WIDTH * scale))
                .height(Length::Fill)
                .style(sidebar_bg),
        )
        // Double-click, like the open panel: one gesture both ways. The
        // button at the bottom still opens it with a single click.
        .on_double_click(Message::ToggleSidebar)
        .on_enter(Message::SidebarHover(true))
        .on_exit(Message::SidebarHover(false))
        .into();
    }

    // Matrix view adapts the strip (UCX manual §26.3): device card,
    // undo/redo, the global masters, Mono Mode, snapshots and groups.
    // Show FX, View Options and Mixer Layout are absent there.
    let in_matrix = matches!(state.view, crate::app::View::Matrix);
    // A little more room above and below the masters than the column's
    // regular rhythm gives them.
    let masters = container(msf_row(state, scale)).padding(iced::Padding {
        top: theme::SPACE_MD * scale,
        bottom: theme::SPACE_MD * scale,
        ..iced::Padding::ZERO
    });
    let mut col = column![
        device_chip(state, scale),
        undo_redo_row(state, scale),
        masters,
    ];
    if in_matrix {
        col = col.push(mono_mode_row(state, scale));
    }
    if state.device.capabilities().fx && !in_matrix {
        col = col.push(fx_row(state, scale));
    }
    if !in_matrix {
        col = col.push(panel(options_panel(state, scale), scale));
    }
    let mut col = col
        .push(panel(snapshots_panel(state, scale), scale))
        .push(panel(groups_panel(state, scale), scale));
    if !in_matrix {
        col = col.push(panel(layout_panel(state, scale), scale));
    }
    let col = col
        .spacing(theme::SPACE_MD * scale)
        .padding(iced::Padding {
            top: theme::SPACE_MD * scale,
            right: theme::SPACE_MD * scale,
            bottom: theme::SPACE_MD * scale,
            left: theme::SPACE_MD * scale,
        })
        .width(Length::Fill);

    // Thin scrollbar, like `app.rs::page` — the default 10px one eats 5%
    // of a 210px column's width when (as with every panel open) the full
    // stack overflows.
    let content = iced::widget::scrollable(col)
        .direction(iced::widget::scrollable::Direction::Vertical(
            theme::thin_scrollbar(),
        ))
        .style(theme::scrollable)
        .width(Length::Fill)
        .height(Length::Fill);

    // The fold toggle sits fixed at the very bottom-right, below the
    // scrollable column: always reachable without scrolling the panels.
    let foot = row![
        iced::widget::Space::new().width(Length::Fill),
        panel_toggle(true, scale),
    ];
    let body = column![
        content,
        container(foot)
            .width(Length::Fill)
            .padding(iced::Padding {
                right: theme::SPACE_MD * scale,
                bottom: theme::SPACE_MD * scale,
                ..iced::Padding::ZERO
            }),
    ]
    .height(Length::Fill);

    // Double-click on any empty part of the column folds it. Controls
    // capture their own presses, so only the gaps and captions reach this.
    mouse_area(
        container(row![edge_line(scale), body.width(Length::Fill)].height(Length::Fill))
        .width(Length::Fixed(anim_w.unwrap_or(DEFAULT_WIDTH * scale)))
        .height(Length::Fill)
        .style(sidebar_bg),
    )
    .on_double_click(Message::ToggleSidebar)
    .on_enter(Message::SidebarHover(true))
    .on_exit(Message::SidebarHover(false))
    .into()
}

/// Whether a panel's body renders at all: it stays in the layout
/// while its collapse/expand tween runs, the way the FX column and
/// the channel strips stay while theirs settle.
fn panel_body_shown(state: &TotalControl, panel_id: Panel) -> bool {
    state.sidebar_panels_open.is_open(panel_id) || state.panel_anims.contains_key(&panel_id)
}

/// One panel's shell: its header over its body, the body clipped to
/// the height its collapse/expand tween has reached while the tween
/// runs (the same `CollapseAnim` law as the strips and the FX
/// column: 1 px/ms, at least 160 ms). Settled, the body renders at
/// its natural height inside a sensor that reports that height back
/// (the tween's full distance); the sensor is the one place the
/// natural height is learned — no panel's rows are summed by hand.
fn panel_shell<'a>(
    state: &TotalControl,
    panel_id: Panel,
    header: Element<'a, Message>,
    body: Element<'a, Message>,
    scale: f32,
) -> Element<'a, Message> {
    let now = Instant::now();
    let anim = state
        .panel_anims
        .get(&panel_id)
        .filter(|a| a.value > 0.0 || !state.sidebar_panels_open.is_open(panel_id));
    let body: Element<'a, Message> = match anim {
        Some(anim) => container(body)
            .width(Length::Fill)
            .height(Length::Fixed(anim.at(now).max(0.0)))
            .clip(true)
            .into(),
        None => iced::widget::Sensor::new(body)
            .on_resize(move |size| Message::PanelBodyResized(panel_id, size.height))
            .into(),
    };
    column![header, body]
        .spacing(theme::SPACE_SM * scale)
        .width(Length::Fill)
        .into()
}

/// Gives one panel its own top margin on top of the outer column's
/// spacing, so two panels sit further apart than two rows inside one of
/// them (`SPACE_TIGHT`) — the sidebar's only structural cue that doesn't
/// rely on color.
fn panel<'a>(content: Element<'a, Message>, scale: f32) -> Element<'a, Message> {
    container(content)
        .padding(iced::Padding {
            top: theme::SPACE_MD * scale,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        })
        .width(Length::Fill)
        .into()
}

/// The device chip's own state word and color, in priority order: a
/// disconnected device outranks the personality it had (the green/amber
/// words describe a card that is actually there), and the mock's
/// "Simulated" would otherwise mask a mock-side disconnect. Pure, so the
/// mapping is pinned by a test (`app`'s own, where states are easy to
/// build).
pub(crate) fn device_state(state: &TotalControl) -> (Color, String) {
    if !state.connected {
        (theme::mred(), "Disconnected".to_string())
    } else if state.device.is_mock() {
        (theme::ysim(), "Simulated".to_string())
    } else if state.device.class_compliant() {
        (theme::ysim(), "Class Compliant".to_string())
    } else if let Some(personality) = state.device.personality_label() {
        // The interface codes (IF0/IF5/PC/AP) stay internal; the chip
        // names the transport in full words.
        let transport = match personality {
            "IF5" | "PC" => "Interrupt",
            "IF0" | "AP" => "Isochronous",
            other => other,
        };
        (theme::GCONN, format!("Proprietary · {transport}"))
    } else {
        (theme::GCONN, "Proprietary".to_string())
    }
}

/// Absorbs what used to be the top bar's own device chip (status dot +
/// "Simulated"/"Connected" label, see `top_bar`) now that this one is
/// the sidebar's device chip and the top bar's copy was removed as a
/// straight duplicate — the status info still needs to live *somewhere*.
///
/// The label names the card's own personality, not just a connection
/// flag: "Proprietary" (the kernel driver speaks RME's protocol and
/// everything in the app works), "Class Compliant" (routing, preamps and
/// clock only; the strips hide the rest), "Simulated" (no hardware). The
/// two non-default states were already named while the default said only
/// "Connected", which left the one users see every day as the one that
/// explained the least.
///
/// Full width like every other row in this column, so it tracks the
/// sidebar as it is dragged, with the identity on one line and the state
/// under it: one line for both wraps "Class Compliant", the longest word,
/// against the default column width (seen live), and a clipped or
/// wrapping state word is worse than a second line. It is a button that
/// opens Settings (2026-10-20), so its `▾` means something
/// again: an earlier one decorated a chip nothing could click, and was
/// removed for that.
fn device_chip(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    // What the connection actually is right now (see `device_state`);
    // the strips hide the controls that only exist on some of those
    // states, so this line is where the user finds out why they are
    // missing, and where a card that vanished shows up as gone.
    let (status_color, status_label) = device_state(state);
    // `model_name()` grows a " (mock)" suffix in mock mode (see
    // `mock.rs`) — that's needed for scene-compatibility checks, but
    // redundant here since the state right next to it already says
    // "Simulated", and the suffix alone was enough to push
    // "Fireface UCX (mock)" past this chip's text budget in a
    // 140px-wide sidebar. Strip it for display only.
    let display_name = state
        .device
        .model_name()
        .strip_suffix(" (mock)")
        .unwrap_or(state.device.model_name());
    let settings = state.device.settings();
    // The device card is the one way into the device's settings: it says
    // what the card is, what state it is in and how it is clocked, and a
    // click on it opens Settings beside it. The gear
    // says "settings"; a caret said "dropdown", and the top bar's clock
    // field opening the same popover made two doors for one room.
    hint(
        button(
            column![
                row![
                    text("\u{25CF}")
                        .size(theme::TEXT_XS * scale)
                        .color(status_color),
                    text(display_name)
                        .size(theme::TEXT_SM * scale)
                        .color(theme::text_primary())
                        .wrapping(iced::advanced::text::Wrapping::None),
                    iced::widget::Space::new().width(Length::Fill),
                    // The gear itself lights orange while the settings
                    // window stands on the Audio tab, with the card's
                    // border (GUI-SPEC §16.10). It is set here, not by
                    // the chip button: this label pins its own colour.
                    text("\u{2699}")
                        .size(15.0 * scale)
                        .color(if state.settings_on(SettingsTab::Audio) {
                            theme::PHANTOM
                        } else if state.connected {
                            theme::text_sec()
                        } else {
                            iced::Color {
                                a: 0.35,
                                ..theme::text_sec()
                            }
                        }),
                ]
                .spacing(theme::SPACE_SM * scale)
                .align_y(iced::Alignment::Center),
                text(status_label)
                    .size(theme::TEXT_SM * scale)
                    .color(status_color),
                text(clock_line(state, &settings.clock_source))
                    .size(theme::TEXT_SM * scale)
                    .color(theme::text_sec())
                    .wrapping(iced::advanced::text::Wrapping::None),
            ]
            .spacing(theme::SPACE_HAIRLINE * scale),
        )
        .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
        .width(Length::Fill)
        .style(theme::chip_button(
            state.settings_on(SettingsTab::Audio),
        ))
        .on_press(Message::ToggleSettingsWindow(SettingsTab::Audio))
        // A narrow sidebar clips a long model name instead of letting it
        // run past the card's border.
        .clip(true),
        if state.connected {
            "Audio Config"
        } else {
            "Audio Config (only while a device is connected)"
        },
        scale,
    )
}

/// The device card's third line: clock source, sample rate and buffer.
/// While a stream is open, use the card's own rate and period. Idle, fall
/// back to the sound server's graph rate/quantum, then the model rate.
pub(crate) fn clock_line(state: &TotalControl, clock_source: &str) -> String {
    let rate = state
        .card_stream
        .map(|c| c.rate)
        .or_else(|| state.engine.map(|e| e.effective_rate()))
        .or_else(|| {
            let r = state.device.settings().sample_rate;
            (r > 0).then_some(r)
        });
    let buffer = state
        .card_stream
        .map(|c| c.period)
        .or_else(|| state.engine.map(|e| e.effective_quantum()))
        .filter(|q| *q > 0);
    match (rate, buffer) {
        (Some(rate), Some(buffer)) => {
            format!("{clock_source}, {}, {buffer}", crate::app::rate_label(rate))
        }
        (Some(rate), None) => format!("{clock_source}, {}", crate::app::rate_label(rate)),
        (None, Some(buffer)) => format!("{clock_source}, {buffer}"),
        (None, None) => clock_source.to_string(),
    }
}

/// Undo/Redo. In direct mode they pop/push the local `undo_stack`/
/// `redo_stack` (see `Message::Undo`'s own doc comment for the capture
/// granularity). In TC-client mode the server journal is the authority and
/// the buttons dim on the served undo/redo depths. A button carries no
/// `on_press` while its stack or depth is empty, via `on_press_maybe`.
fn undo_redo_row(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    // In TC-client mode the server journal is the authority: the buttons
    // dim on the served undo/redo depths. In direct mode they gate on the
    // local stacks.
    let (can_undo, can_redo) = if state.tc_client.is_some() {
        (state.tc_undo_depth > 0, state.tc_redo_depth > 0)
    } else {
        (!state.undo_stack.is_empty(), !state.redo_stack.is_empty())
    };
    row![
        hint(
            button(centered_label_wide("\u{2039} undo", theme::TEXT_MD * scale))
                .padding([theme::SPACE_MD * scale, theme::SPACE_SM * scale])
                .width(Length::Fill)
                .style(theme::undo_redo_button(can_undo))
                .on_press_maybe(can_undo.then_some(Message::Undo)),
            "Undo (Ctrl+Z)",
            scale,
        ),
        hint(
            button(centered_label_wide("redo \u{203a}", theme::TEXT_MD * scale))
                .padding([theme::SPACE_MD * scale, theme::SPACE_SM * scale])
                .width(Length::Fill)
                .style(theme::undo_redo_button(can_redo))
                .on_press_maybe(can_redo.then_some(Message::Redo)),
            "Redo (Ctrl+Shift+Z)",
            scale,
        ),
    ]
    .spacing(theme::SPACE_TIGHT * scale)
    .width(Length::Fill)
    .into()
}

/// The global row, TotalMix's Mute/Solo/Fader masters.
///
/// * `M` is on from the start and its group is automatic: every mute joins
///   it. A press unmutes the whole group and shows the pause mark; the next
///   press mutes it again (`Message::GlobalMuteToggle`). A click on a member
///   toggles it and takes it out of the group.
/// * `S` is the same for solos (`Message::GlobalSoloToggle`).
/// * `F` is the global fader group: Shift+click a strip or its fader to add
///   or remove it, and the members' caps take the group colour. A press
///   turns it off and deletes the group; the members lose the colour and
///   the membership. With nothing selected it is disabled, since there
///   is nothing to gang.
/// * `DIM` flips `RmeDevice::set_dim`, the switch the front-panel DIM
///   button toggles, which had no on-screen control at all. RME-protocol
///   only, so it is absent in Class Compliant mode.
/// One master cell: a normal strip button, a little taller than the
/// strip buttons (25 px at scale 1 against their 19 px), filling the
/// column width. The label fills it, so the letter centres in both axes.
fn master_cell<'a>(
    content: Element<'a, Message>,
    scale: f32,
) -> iced::widget::Button<'a, Message> {
    button(content)
        .padding(0)
        .height(25.0 * scale)
        .width(Length::Fill)
}

fn msf_row(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let any_pfl = crate::app::any_channel_pfl(state);
    let has_group = crate::app::temporary_group_exists(state);
    let pfl = state.control_room.pfl_replaces_solo;
    // Mute and solo start engaged and have no idle face. The face is
    // derived from the enable and the selections: bright while the set
    // acts (a selection is present and the master is engaged), dimmed in
    // its hue while engaged with an empty set, and the dim pause tint
    // while suspended with selections still present. A suspended master
    // with no selection shows the empty (off) face, not pause.
    let mute_has_members = crate::app::any_mute_selection(state);
    let mute_pause = state.mute_master.suspended && mute_has_members;
    let solo_has_members = if pfl {
        any_pfl
    } else {
        crate::app::any_solo_selection(state)
    };
    let solo_pause = !pfl && state.solo_master.suspended && solo_has_members;
    let fader_color = theme::group_temporary();
    // The normal strip-button presentation, pause marks included.
    let mute_content = centered_master_label(
        "M",
        theme::TEXT_STRIP_BUTTON * scale,
        theme::mute_color(),
        mute_pause,
        true,
    );
    let solo_label = if pfl && any_pfl { "F" } else { "S" };
    let solo_content = centered_master_label(
        solo_label,
        theme::TEXT_STRIP_BUTTON * scale,
        theme::solo_color(),
        solo_pause,
        false,
    );
    let r = row![
        hint(
            master_cell(mute_content, scale)
                .style(theme::master_toggle(
                    mute_pause,
                    mute_has_members,
                    theme::mute_color(),
                ))
                .on_press(Message::GlobalMuteToggle),
            if mute_pause {
                "Mute master: engage the held mutes"
            } else {
                "Mute master: switch the active mutes off"
            },
            scale,
        ),
        hint(
            master_cell(solo_content, scale)
                .style(theme::master_toggle(
                    solo_pause,
                    solo_has_members,
                    theme::solo_color(),
                ))
                .on_press(Message::GlobalSoloToggle),
            if pfl && any_pfl {
                "PFL master: cancel the active PFL"
            } else if pfl {
                "PFL master: no input is listening"
            } else if solo_pause {
                "Solo master: engage the held solos"
            } else {
                "Solo master: switch the active solos off"
            },
            scale,
        ),
        hint(
            master_cell(
                centered_label_fixed("F", theme::TEXT_STRIP_BUTTON * scale),
                scale,
            )
            .style(theme::master_toggle(
                false,
                state.fader_ganged,
                fader_color,
            ))
            .on_press_maybe(has_group.then_some(Message::FaderGroupToggle)),
            if state.fader_ganged {
                "Fader master: ungang the stored group"
            } else if has_group {
                "Fader master: gang the Shift-clicked channels"
            } else {
                "Shift-click a strip to build the fader group"
            },
            scale,
        ),
    ]
    .spacing(theme::SPACE_TIGHT * scale)
    .width(Length::Fill);
    r.into()
}

/// Mono Mode on its own line under the masters, matrix view only:
/// with it on, a Matrix action is valid for the one clicked channel;
/// with it off, actions are valid for the stereo pair.
fn mono_mode_row(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    hint(
        button(centered_label_wide("MONO MODE", theme::TEXT_SM * scale))
            .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
            .width(Length::Fill)
            .style(theme::toggle_button(state.matrix_mono, theme::ACCENT))
            .on_press(Message::ToggleMatrixMono),
        "Patch single channels in the Matrix",
        scale,
    )
    .into()
}

/// The FX toggle on its own line under the masters, where TotalMix
/// keeps it: the Reverb/Echo column slides out between the mixer and
/// this panel while it is open. The toggle is a button the size of
/// the `excl. solo` cell, lit while the panel is open, in the row's
/// left column. Directly behind it (immediately to its right, on
/// the sidebar face — no track under the value) the DSP load
/// percentage sits in a slot exactly as wide as `100%`,
/// right-aligned inside the slot, so the value's units and decade
/// digit stay in the same place between 0% and 100% and nothing
/// jumps sideways.
fn fx_row(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let open = state.show_fx_panel;
    let load_w = crate::widgets::dialog::text_width("100%", theme::TEXT_SM * scale);
    let load_slot = container(
        text(format!("{}%", state.dsp_load_percent.min(100)))
            .size(theme::TEXT_SM * scale)
            .color(theme::text_primary()),
    )
    .width(Length::Fixed(load_w))
    .height(SEGMENT_CELL_H * scale)
    .align_x(iced::Alignment::End)
    .align_y(iced::Alignment::Center);
    let load = container(load_slot)
        .width(Length::Fill)
        .height(SEGMENT_CELL_H * scale)
        .align_x(iced::Alignment::Start)
        .align_y(iced::Alignment::Center);
    let track: Element<'_, Message> = container(
        button(centered_label_fixed("Show FX", theme::TEXT_SM * scale))
            .padding([0.0, theme::SPACE_TIGHT * scale])
            .width(Length::Fill)
            .height(SEGMENT_CELL_H * scale)
            .style(theme::segment_cell(open))
            .on_press(Message::ToggleFxPanel),
    )
    .padding(theme::SPACE_TIGHT * scale)
    .width(Length::Fill)
    .height(SLOT_BTN_H * scale)
    .style(theme::segment_track)
    .into();
    let track: Element<'_, Message> = row![track, load]
        .spacing(theme::SPACE_HAIRLINE * scale)
        .align_y(iced::Alignment::Center)
        .into();
    hint(
        track,
        if open {
            "Hide the Reverb and Echo panel"
        } else {
            "Show the Reverb and Echo panel"
        },
        scale,
    )
}

/// A short tooltip under a sidebar control, in the same chip as the panel
/// toggle's.
fn hint<'a>(
    content: impl Into<Element<'a, Message>>,
    label: &'a str,
    scale: f32,
) -> Element<'a, Message> {
    iced::widget::tooltip(
        content,
        container(text(label).size(theme::TEXT_DIALOG * scale))
            .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
            .style(theme::chip),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

/// One panel's header — the sidebar's only structure. The same
/// vocabulary as the mixer's `section_header` (accent tick, label, rule
/// trailing right) at sidebar scale, with a collapse chevron at the end. This replaced a boxed chip: four
/// identical bordered headers stacked in one column gave the panels
/// exactly the weight of the controls inside them, so neither read as
/// either.
fn panel_header(label: &str, open: bool, on_toggle: Message, scale: f32) -> Element<'_, Message> {
    // The whole header is the toggle, the way collapsible sections work
    // in editors and design tools: the old "−"/"+" was a 10px target at
    // the far end of the rule, and nothing about the label said it folds.
    // The chevron (Inter covers U+25BE/U+25B8) says which way it is.
    button(
        row![
            container(
                iced::widget::Space::new()
                    .width(3.0 * scale)
                    .height(12.0 * scale)
            )
            .style(theme::accent_bar),
            text(label.to_uppercase())
                .size(theme::TEXT_SM * scale)
                .color(theme::text_primary()),
            iced::widget::rule::horizontal(1),
            // No color of its own: it takes `header_button`'s, which is
            // what lights up under the cursor.
            text(if open { "\u{25BE}" } else { "\u{25B8}" }).size(theme::TEXT_MD * scale),
        ]
        .spacing(theme::SPACE_SM * scale)
        .align_y(iced::Alignment::Center)
        .width(Length::Fill),
    )
    .padding([theme::SPACE_TIGHT * scale, 0.0])
    .width(Length::Fill)
    .style(theme::header_button)
    .on_press(on_toggle)
    .into()
}

/// The caption cell of an Options row — dimmer than the control labels it
/// captions and fixed-width, so the four rows' controls line up in a
/// column of their own instead of every caption eating a full line of the
/// panel's width above its row.
fn sub_label(label: &str, scale: f32) -> Element<'_, Message> {
    text(label)
        .size(theme::TEXT_SM * scale)
        .color(theme::text_sec())
        .width(Length::Fixed(OPTIONS_LABEL_W * scale))
        .into()
}

/// One Options row: caption on the left, control filling the rest.
/// `None` for the row that continues the caption above it (the `2 row` /
/// `2 row in` half of the `show` pair): the empty cell keeps its control
/// aligned with the row above rather than sliding left under the caption.
fn options_row<'a>(
    caption: Option<&'a str>,
    control: Element<'a, Message>,
    scale: f32,
) -> Element<'a, Message> {
    let caption: Element<'a, Message> = match caption {
        Some(label) => sub_label(label, scale),
        None => iced::widget::Space::new()
            .width(Length::Fixed(OPTIONS_LABEL_W * scale))
            .into(),
    };
    row![caption, control]
        .spacing(theme::SPACE_SM * scale)
        .align_y(iced::Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// A 2-way segmented switch: one side lit, a press on either side
/// sends that side's message (`None` leaves a side inert).
fn segmented_row<'a>(
    left_label: &'a str,
    right_label: &'a str,
    left_active: bool,
    on_left: Option<Message>,
    on_right: Option<Message>,
    scale: f32,
) -> Element<'a, Message> {
    segment_track(
        button(centered_label_fixed(left_label, theme::TEXT_SM * scale))
            .padding([0.0, theme::SPACE_TIGHT * scale])
            .width(Length::Fill)
            .height(SEGMENT_CELL_H * scale)
            .style(theme::segment_cell(left_active))
            .on_press_maybe(on_left)
            .into(),
        button(centered_label_fixed(right_label, theme::TEXT_SM * scale))
            .padding([0.0, theme::SPACE_TIGHT * scale])
            .width(Length::Fill)
            .height(SEGMENT_CELL_H * scale)
            .style(theme::segment_cell(!left_active))
            .on_press_maybe(on_right)
            .into(),
        scale,
    )
}

/// An N-way segmented switch in the shared track: `(label, lit, message)`
/// per cell, `None` leaving a cell inert.
fn segmented<'a>(cells: &[(&'a str, bool, Option<Message>)], scale: f32) -> Element<'a, Message> {
    let mut r = row![].spacing(theme::SPACE_HAIRLINE * scale);
    for (label, lit, msg) in cells {
        r = r.push(
            button(centered_label_fixed(*label, theme::TEXT_SM * scale))
                .padding([0.0, theme::SPACE_TIGHT * scale])
                .width(Length::Fill)
                .height(SEGMENT_CELL_H * scale)
                .style(theme::segment_cell(*lit))
                .on_press_maybe(msg.clone()),
        );
    }
    container(r)
        .padding(theme::SPACE_TIGHT * scale)
        .width(Length::Fill)
        .height(SLOT_BTN_H * scale)
        .style(theme::segment_track)
        .into()
}

/// Wraps two switch cells in the shared `theme::segment_track`.
fn segment_track<'a>(
    left: Element<'a, Message>,
    right: Element<'a, Message>,
    scale: f32,
) -> Element<'a, Message> {
    container(row![left, right].spacing(theme::SPACE_HAIRLINE * scale))
        .padding(theme::SPACE_TIGHT * scale)
        .width(Length::Fill)
        .height(SLOT_BTN_H * scale)
        .style(theme::segment_track)
        .into()
}

/// Which slot grid a slot-name edit belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Snapshot,
    Layout,
}

/// The slot cell currently being renamed in place: its one-based slot,
/// the edit buffer, and the messages typing and Enter produce.
pub struct SlotNameEdit<'a> {
    pub slot: u8,
    pub buf: &'a str,
    pub on_input: fn(String) -> Message,
    pub on_submit: Message,
}

/// Numbered slots (Snapshots, Mixer Layouts) as a two-column grid of
/// equal cells, like the slot buttons on a hardware console, instead of a
/// list of full-width rows: eight rows of "Mix n" were the tallest thing
/// in the column for the least information. The selected slot is a switch
/// position, not an "on" state, so it takes `segment_button`'s graphite
/// thumb, same as every other position in this column. A double press on
/// a cell renames it in place (handled by the caller): the cell becomes
/// the text field, at the same height as the button it replaces.
fn slot_grid<'a>(
    count: u8,
    prefix: &'a str,
    names: Option<&'a [String]>,
    active: Option<usize>,
    dirty: bool,
    stored: &[bool],
    on_press: fn(u8) -> Message,
    edit: Option<SlotNameEdit<'a>>,
    scale: f32,
) -> Element<'a, Message> {
    let mut grid = column![].spacing(theme::SPACE_TIGHT * scale);
    for first in (1..=count).step_by(2) {
        let mut line = row![].spacing(theme::SPACE_TIGHT * scale);
        for n in first..=(first + 1).min(count) {
            let is_active = active == Some(n as usize);
            // An empty slot is still clickable (selecting it is how you
            // pick where "store" writes), but it reads as empty.
            let is_stored = stored.get((n - 1) as usize).copied().unwrap_or(false);
            let name_color = if is_stored || is_active {
                None
            } else {
                Some(Color {
                    a: 0.45,
                    ..theme::text_sec()
                })
            };
            // The selected slot, modified since it was recalled or stored,
            // carries an amber dot: TotalMix flashes the button instead.
            let slot_name = names
                .and_then(|names| names.get((n - 1) as usize))
                .filter(|name| !name.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("{prefix} {n}"));
            let label: Element<'a, Message> = if is_active && dirty {
                row![
                    text(slot_name.clone())
                        .size(theme::TEXT_SM * scale)
                        .color_maybe(name_color),
                    text("\u{25CF}")
                        .size(theme::TEXT_MICRO * scale)
                        .color(theme::ysim()),
                ]
                .spacing(theme::SPACE_SM * scale)
                .align_y(iced::Alignment::Center)
                .into()
            } else {
                text(slot_name.clone())
                    .size(theme::TEXT_SM * scale)
                    .color_maybe(name_color)
                    .into()
            };
            let tip = if is_stored {
                format!("Recall {slot_name} — double-click to rename")
            } else {
                "Empty: select it, then store — double-click to rename".to_string()
            };
            if let Some(edit) = &edit {
                if edit.slot == n {
                    line = line.push(
                        container(
                            iced::widget::text_input("", edit.buf)
                                .id(crate::app::SLOT_NAME_INPUT_ID)
                                .on_input(edit.on_input)
                                .on_submit(edit.on_submit.clone())
                                .size(theme::TEXT_SM * scale)
                                .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
                                .width(Length::Fill),
                        )
                        .width(Length::Fill)
                        .height(SLOT_BTN_H * scale)
                        .center_y(Length::Fixed(SLOT_BTN_H * scale)),
                    );
                    continue;
                }
            }
            line = line.push(iced::widget::tooltip(
                button(container(label).center_x(Length::Fill))
                    .padding([theme::SPACE_SM * scale, theme::SPACE_SM * scale])
                    .width(Length::Fill)
                    .height(SLOT_BTN_H * scale)
                    .style(theme::segment_button(is_active))
                    .on_press(on_press(n)),
                container(text(tip).size(theme::TEXT_DIALOG * scale))
                    .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
                    .style(theme::chip),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        grid = grid.push(line);
    }
    grid.width(Length::Fill).into()
}

/// The in-place name edit for one slot grid, present only while that
/// grid's rename is open.  Both grids share the one edit state.
fn slot_edit<'a>(state: &'a TotalControl, kind: SlotKind) -> Option<SlotNameEdit<'a>> {
    let (edit_kind, slot) = state.slot_name_edit?;
    if edit_kind != kind {
        return None;
    }
    Some(SlotNameEdit {
        slot: slot as u8,
        buf: &state.slot_name_buf,
        on_input: Message::SlotNameChanged,
        on_submit: Message::SlotNameCommit,
    })
}

/// The trailing "store" action of the Snapshot and Mixer Layout panels —
/// right-aligned, flat text, the same weight as the panel's own collapse
/// toggle. It names the slot it will write ("store to Mix 3"), so an
/// overwrite is never a surprise, and is disabled, saying why, until a
/// slot is selected (it used to look live and do nothing).
fn store_row(
    prefix: &str,
    active: Option<usize>,
    name: Option<&str>,
    on_press: Message,
    scale: f32,
) -> Element<'static, Message> {
    let label = match active {
        Some(n) => format!(
            "store to {}",
            name.filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{prefix} {n}"))
        ),
        None => "select a slot to store".to_string(),
    };
    container(
        button(centered_label_auto(label, theme::TEXT_SM * scale))
            .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
            .height(SLOT_BTN_H * scale)
            .style(theme::ghost_button)
            .on_press_maybe(active.map(|_| on_press)),
    )
    .width(Length::Fill)
    .align_x(iced::Alignment::End)
    .into()
}

/// TotalMix's Options panel, cut to what this app can actually do:
/// rows (TotalMix's "2 Row", `Message::SetRowMode`), names user/orig.
/// (TotalMix's "Show Names", `Message::SetShowOriginalNames`),
/// routing submix/free (`Message::SetRoutingMode`) and the meters
/// row's two independent toggles: "post fx" (where the backend
/// carries a post-effects meter tap, `Message::SetMeterPostFx`) and
/// "rms" (the numeric strength readout's source,
/// `Message::SetMeterReadoutRms`). The two toggles are independent:
/// neither excludes the other. The rest of
/// TotalMix's panel was dropped rather than shown as dead switches:
/// "show: trim" has no counterpart here.
fn options_panel(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let header = panel_header(
        "options",
        state.sidebar_panels_open.options,
        Message::ToggleSidebarPanel(Panel::Options),
        scale,
    );

    if !panel_body_shown(state, Panel::Options) {
        return header;
    }

    let mut body = column![]
        .spacing(theme::SPACE_SM * scale)
        .width(Length::Fill);

    use crate::app::RowMode;
    body = body.push(options_row(
        Some("rows"),
        segmented(
            &[("3", RowMode::Three), ("2", RowMode::Two)]
            .map(|(label, mode)| {
                (
                    label,
                    state.row_mode == mode,
                    Some(Message::SetRowMode(mode)),
                )
            }),
            scale,
        ),
        scale,
    ));

    // TotalMix's "Show Names": user shows the custom labels, orig.
    // shows the factory profile names. Always enabled: the choice is
    // remembered even before the first rename, and a label added later
    // while orig. is selected stays hidden until user is chosen.
    let names = segmented_row(
        "user",
        "orig.",
        !state.show_original_names,
        Some(Message::SetShowOriginalNames(false)),
        Some(Message::SetShowOriginalNames(true)),
        scale,
    );
    body = body.push(options_row(Some("names"), names, scale));

    // TotalMix's View Options > Routing Mode (UC manual 26.5.1): Submix binds
    // every strip's fader to the selected hardware output, Free to the
    // strip's own target.  Both edit one routing per fader change.
    use crate::app::RoutingMode;
    body = body.push(options_row(
        Some("routing"),
        segmented_row(
            "submix",
            "free",
            state.routing_mode == RoutingMode::Submix,
            Some(Message::SetRoutingMode(RoutingMode::Submix)),
            Some(Message::SetRoutingMode(RoutingMode::Free)),
            scale,
        ),
        scale,
    ));

    // TotalMix's "Meters" row: two independent toggles, as in
    // TotalMix's View Options and TotalMix Remote's options card.
    // "post fx" switches bars and numeric readouts between the
    // device's pre-effects meter pages (the standard position) and
    // its post-effects pages; it is shown only when the backend
    // carries both taps (`post_fx_available`), since other backends
    // have one tap and nothing to switch.  "rms" switches the
    // strips' numeric strength readout between the peak word (off,
    // the standard) and the RMS display level (on: the
    // sine-normalised RMS word, the bar's own law); the meter bars
    // always follow RMS either way.  The toggles are independent:
    // neither excludes the other.  Both are GUI-local presentation
    // state, like rows/names/routing.
    // The cells follow the options card's own convention: lit cells
    // in the shared segment track (`segmented`), with no illuminated
    // per-button outline.  Each cell's lit state is its own toggle's,
    // so both cells can be lit at once.
    let mut meters: Vec<(&str, bool, Option<Message>)> = Vec::new();
    if state.device.post_fx_available() {
        meters.push((
            "post fx",
            state.meter_post_fx,
            Some(Message::SetMeterPostFx(!state.meter_post_fx)),
        ));
    }
    meters.push((
        "rms",
        state.meter_readout_rms,
        Some(Message::SetMeterReadoutRms(!state.meter_readout_rms)),
    ));
    body = body.push(options_row(Some("meters"), segmented(&meters, scale), scale));

    // Solo/PFL mode toggles (TMFX Settings > Mixer). `live` is Live Mode:
    // PFL replaces Solo on the input and playback strips. `excl. solo` is
    // Exclusive Solo/PFL: one Solo or PFL active at a time. Both are
    // TCS-state (block-3 0x0023 / 0x0041), so a press sends the same
    // control-room message the dialog uses and the served state adopts the
    // result for every client.
    // The same track convention as the meters row and the other
    // option rows: each toggle lights its own cell in the shared
    // segment track, with no illuminated per-button outline.  The
    // two toggles are independent.
    body = body.push(segmented(
        &[
            (
                "excl. solo",
                state.control_room.exclusive_solo_pfl,
                Some(Message::ControlRoomExclusiveSoloPfl(
                    !state.control_room.exclusive_solo_pfl,
                )),
            ),
            (
                "live",
                state.control_room.pfl_replaces_solo,
                Some(Message::ControlRoomPflReplacesSolo(
                    !state.control_room.pfl_replaces_solo,
                )),
            ),
        ],
        scale,
    ));

    panel_shell(state, Panel::Options, header, body.into(), scale)
}

/// The shared height of the slot buttons (Mix/Layout cells and
/// their store/edit/clear actions): the Mix1 cell's natural height,
/// padding plus text line at scale 1.
const SLOT_BTN_H: f32 = 25.0;

/// The groups card's buttons take the strip's `M` button proportions:
/// the strip button height and the strip button font, so a group cell
/// reads as the same control as the `M`/`S` pair on the strip.
const GROUP_BTN_H: f32 = totalcontrol_layout::BUTTON_H;

/// The Options segmented cell height: the shared button height minus the
/// track's top and bottom padding, so a whole segmented row stands at
/// `SLOT_BTN_H` like every other button in the card.
const SEGMENT_CELL_H: f32 = SLOT_BTN_H - 2.0 * theme::SPACE_TIGHT;

const SNAPSHOT_COUNT: u8 = 8;

/// Real — "Mix 1".."Mix 8" through the existing scene save/load
/// machinery (`scenes.rs`, `RmeDevice::capture_scene`/`apply_scene`),
/// mirroring `Message::SceneSave`/`SceneLoad` almost verbatim (see
/// `app.rs`'s own handlers).
///
/// Slots are a two-column grid (`slot_grid`), the selected one in the
/// same graphite thumb as every other switch position in this column.
fn snapshots_panel(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let header = panel_header(
        "snapshots",
        state.sidebar_panels_open.snapshots,
        Message::ToggleSidebarPanel(Panel::Snapshots),
        scale,
    );

    if !panel_body_shown(state, Panel::Snapshots) {
        return header;
    }

    let mut body = column![]
        .spacing(theme::SPACE_TIGHT * scale)
        .width(Length::Fill);

    body = body.push(slot_grid(
        SNAPSHOT_COUNT,
        "Mix",
        Some(&state.snapshot_names),
        state.active_snapshot,
        state.snapshot_dirty,
        &state.stored_snapshots,
        Message::SnapshotClicked,
        slot_edit(state, SlotKind::Snapshot),
        scale,
    ));
    body = body.push(store_row(
        "Mix",
        state.active_snapshot,
        state
            .active_snapshot
            .and_then(|n| state.snapshot_names.get(n - 1))
            .map(String::as_str),
        Message::SnapshotStore,
        scale,
    ));
    panel_shell(state, Panel::Snapshots, header, body.into(), scale)
}

/// Real — 4 storage places per kind, each with its own membership
/// and link toggle. See `Group`'s own doc comment for the membership
/// model and `app.rs`'s propagation logic for how a linked group
/// actually affects Mute/Solo/Volume.
///
/// The three link cells keep the full-strength fill: a linked group is
/// the one thing in this panel that changes what the mixer does, so it
/// stays the loudest state the sidebar has.
/// Whether a group storage cell takes a press. An existing group
/// toggles; an empty place takes a press only inside an edit or
/// clear session, where choosing it is meaningful. An empty place
/// in idle mode is no dead control (E19 F7, the F-master law).
pub(crate) fn group_cell_pressable(edit_open: bool, clearing: bool, exists: bool) -> bool {
    exists || edit_open || clearing
}

fn groups_panel(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let header = panel_header(
        "groups",
        state.sidebar_panels_open.groups,
        Message::ToggleSidebarPanel(Panel::Groups),
        scale,
    );

    if !panel_body_shown(state, Panel::Groups) {
        return header;
    }

    let mut body = column![]
        .spacing(theme::SPACE_TIGHT * scale)
        .width(Length::Fill);

    // Column captions at the panel label size, over the `M1`/`S1`/`1`
    // cells they name.
    body = body.push(
        row![
            text("mute")
                .size(theme::TEXT_SM * scale)
                .color(theme::text_sec())
                .width(Length::Fill)
                .center(),
            text("solo")
                .size(theme::TEXT_SM * scale)
                .color(theme::text_sec())
                .width(Length::Fill)
                .center(),
            text("fader")
                .size(theme::TEXT_SM * scale)
                .color(theme::text_sec())
                .width(Length::Fill)
                .center(),
        ]
        .spacing(theme::SPACE_TIGHT * scale),
    );

    let target = state.group_edit.as_ref().and_then(|edit| edit.target);
    for (i, g) in state.groups.iter().enumerate() {
        // While a session is open the storage places flash to say "pick
        // me"; once one is chosen only it keeps flashing, and the others
        // show their steady link state.
        let cell = |linked: bool,
                    colour: iced::Color,
                    label: String,
                    link: GroupLink,
                    exists: bool|
         -> Element<'_, Message> {
            let is_target = target == Some((i, link));
            let flashing = (state.group_edit.is_some()
                && (target.is_none() || is_target))
                || state.group_clearing;
            let lit = if flashing { state.group_flash } else { linked };
            // A created group carries a small line at the very bottom
            // of its cell in the group colour, engaged or not (as on
            // the RME Remote's Groups card), so an existing-but-off
            // group reads differently from an empty place.  The line
            // overlays the cell's bottom edge — it does not sit under
            // the label — inset by the corner radius so it never
            // crosses the rounded corners.
            let underline = container(
                container(iced::widget::Space::new())
                    .width(Length::Fill)
                    .height(Length::Fixed(3.0 * scale))
                    .style(move |_theme: &iced::Theme| container::Style {
                        background: Some(iced::Background::Color(if exists {
                            colour
                        } else {
                            iced::Color::TRANSPARENT
                        })),
                        ..container::Style::default()
                    }),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(iced::Alignment::End)
            .padding(iced::Padding {
                left: theme::RADIUS_SM * scale,
                right: theme::RADIUS_SM * scale,
                bottom: 2.0 * scale,
                ..iced::Padding::ZERO
            });
            button(iced::widget::stack![
                centered_label_wide(label, theme::TEXT_STRIP_BUTTON * scale),
                underline,
            ])
            .padding(0)
            .width(Length::Fill)
            .height(GROUP_BTN_H * scale)
            .style(theme::toggle_button(lit, colour))
            .on_press_maybe(
                group_cell_pressable(state.group_edit.is_some(), state.group_clearing, exists)
                    .then_some(Message::GroupLinkToggle(i, link)),
            )
            .into()
        };
        body = body.push(
            row![
                cell(
                    g.mute_linked,
                    theme::group_mute(),
                    format!("M{}", i + 1),
                    GroupLink::Mute,
                    !g.mute_members.is_empty(),
                ),
                cell(
                    g.solo_linked,
                    theme::group_solo(),
                    format!("S{}", i + 1),
                    GroupLink::Solo,
                    !g.solo_members.is_empty(),
                ),
                cell(
                    g.fader_linked,
                    theme::group_fader(i),
                    format!("{}", i + 1),
                    GroupLink::Fader,
                    !g.fader_members.is_empty(),
                ),
            ]
            .spacing(theme::SPACE_TIGHT * scale),
        );
    }

    // The button says what the next press does: opening a session, or
    // committing the storage place that is flashing.
    let edit_label = match state.group_edit.as_ref() {
        Some(edit) if edit.target.is_some() => "end edit",
        _ => "edit",
    };
    body = body.push(
        row![
            button(centered_label_wide(edit_label, theme::TEXT_STRIP_BUTTON * scale))
                .padding(0)
                .width(Length::Fill)
                .height(GROUP_BTN_H * scale)
                .style(theme::segment_button(state.group_edit.is_some()))
                .on_press(Message::GroupEditToggle),
            button(centered_label_wide("clear", theme::TEXT_STRIP_BUTTON * scale))
                .padding(0)
                .width(Length::Fill)
                .height(GROUP_BTN_H * scale)
                .style(theme::segment_button(state.group_clearing))
                .on_press(Message::GroupClear),
        ]
        .spacing(theme::SPACE_TIGHT * scale),
    );

    panel_shell(state, Panel::Groups, header, body.into(), scale)
}

const LAYOUT_COUNT: u8 = 6;

/// Real — a layout is `state.collapsed` (which strips are collapsed;
/// there's no strip-reordering yet, so that's the whole story),
/// persisted to disk per slot (see `layouts.rs`, mirroring `scenes.rs`'s
/// own file-per-slot pattern). TotalMix's "all/submix" scope row is not
/// here: a layout is not scoped per submix in this app's model.
fn layout_panel(state: &TotalControl, scale: f32) -> Element<'_, Message> {
    let header = panel_header(
        "mixer layout",
        state.sidebar_panels_open.layout,
        Message::ToggleSidebarPanel(Panel::Layout),
        scale,
    );

    if !panel_body_shown(state, Panel::Layout) {
        return header;
    }

    let mut body = column![]
        .spacing(theme::SPACE_TIGHT * scale)
        .width(Length::Fill);

    // In TC-client mode the served slot occupancy decides the dots;
    // standalone, the local workspace slots do.
    let layouts_stored: Vec<bool> = if state.tc_client.is_some() {
        state.layout_occupied.to_vec()
    } else {
        state.layouts.iter().map(Option::is_some).collect()
    };
    body = body.push(slot_grid(
        LAYOUT_COUNT,
        "Layout",
        Some(&state.layout_names),
        state.active_layout,
        state.layout_dirty,
        &layouts_stored,
        Message::LayoutClicked,
        slot_edit(state, SlotKind::Layout),
        scale,
    ));
    body = body.push(store_row(
        "Layout",
        state.active_layout,
        state
            .active_layout
            .and_then(|n| state.layout_names.get(n - 1))
            .map(String::as_str),
        Message::LayoutStore,
        scale,
    ));

    panel_shell(state, Panel::Layout, header, body.into(), scale)
}
