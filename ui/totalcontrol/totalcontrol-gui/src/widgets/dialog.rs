//! Shared settings-dialog primitives.
//!
//! The GUI spec (§1.1) defines the settings-dialog behaviour once:
//! changes apply as they are made, the dialog stays open, a single
//! right-aligned `Close` dismisses it, and a section that is not enabled
//! is grayed out. These helpers are the single place that behaviour is
//! built, so every settings dialog looks and acts the same:
//!
//! - [`section`], [`help`] — the level-1 title and the muted help line.
//! - [`check`], [`radio_choice`] — controls that gray out when their
//!   section is disabled (no handler → iced `Disabled` → the one
//!   `theme::disabled_text` appearance).
//! - [`tab_strip`] — the one tab-row construction: `settings_tab`
//!   buttons, the selected tab unpressed; the selected tab takes the
//!   page surface and joins the content below it.
//! - [`action_button`], [`primary_button`], [`footer`] — action buttons
//!   right-aligned in a fixed order; `Cancel` sits left of `OK` when a
//!   dialog needs a confirmation pair.
//! - [`header`] — the standard dialog header band: the dialog name
//!   centred horizontally and vertically on the gray header surface.
//! - [`guarded_footer`] — a footer for a dialog body that fills its
//!   card to the edges: the actions stand the standard dialog edge
//!   distance (`theme::DIALOG_EDGE_PAD`) from the right and bottom
//!   edges. A dialog whose card already pads its body gets the same
//!   distance from the card padding and uses [`footer`] plain.
//! - [`MenuPick`] — the one picker field for every list-alike
//!   selector (§1.1): its open menu is the central menu card
//!   (`super::menu`), at the dialog text size, whatever the host
//!   surface's face size or alignment.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer as core_renderer;
use iced::advanced::text::{self as core_text, Text as CoreText};
use iced::advanced::widget::tree::Tree;
use iced::advanced::{Clipboard, Layout, Overlay, Shell, Widget};
use iced::event::Event;
use iced::widget::{button, checkbox, column, container, radio, row, scrollable, text, Space};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Point, Rectangle, Size,
    Vector,
};

use iced::advanced::renderer::Renderer as _;
use iced::advanced::text::Renderer as _;

use crate::app::Message;
use crate::theme;

use super::strip;

/// A level-1 section title: the label followed by a hairline rule.
pub fn section(label: &'static str, scale: f32) -> Element<'static, Message> {
    row![
        text(label)
            .color(theme::text_sec())
            .size(theme::TEXT_DIALOG * scale),
        iced::widget::rule::horizontal(1),
    ]
    .spacing(theme::SPACE_MD * scale)
    .align_y(iced::Alignment::Center)
    .into()
}

/// A plain section title: secondary-colour text, no rule line
/// (GUI-SPEC §16.11, level 3).
pub fn section_title(label: &'static str, scale: f32) -> Element<'static, Message> {
    text(label)
        .color(theme::text_sec())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

/// A plain section title with a short tooltip. The tooltip carries
/// the few words the title alone does not say (GUI-SPEC §1.3).
pub fn section_title_tip(
    label: &'static str,
    tip: String,
    scale: f32,
) -> Element<'static, Message> {
    strip::hint_at(
        text(label)
            .color(theme::text_sec())
            .size(theme::TEXT_DIALOG * scale),
        tip,
        scale,
        theme::TEXT_DIALOG * scale,
    )
}

/// A muted help line. Settings dialogs carry short labels only; the
/// explanations live in the manual.
pub fn help(label: &'static str, scale: f32) -> Element<'static, Message> {
    text(label)
        .color(theme::text_sec())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

/// A checkbox. With `enabled = false` it has no toggle handler, so iced
/// renders it `Disabled` and it grays out with the section.
pub fn check(
    label: &'static str,
    value: bool,
    message: Message,
    enabled: bool,
    scale: f32,
) -> Element<'static, Message> {
    let mut cb = checkbox(value)
        .label(label)
        .text_size(theme::TEXT_DIALOG * scale)
        .style(theme::checkbox);
    if enabled {
        cb = cb.on_toggle(move |_| message.clone());
    }
    cb.into()
}

/// A radio button, grayed out with its section when `enabled = false`.
/// iced radios have no disabled status, so a disabled choice renders as
/// muted text with a filled/empty dot instead of an interactive control.
pub fn radio_choice(
    label: &'static str,
    selected: bool,
    message: Message,
    enabled: bool,
    scale: f32,
) -> Element<'static, Message> {
    if enabled {
        radio(label, true, Some(selected), move |_| message.clone())
            .size(16.0 * scale)
            .text_size(theme::TEXT_DIALOG * scale)
            .style(theme::radio)
            .into()
    } else {
        text(format!("{} {label}", if selected { "●" } else { "○" }))
            .color(theme::disabled_text())
            .size(theme::TEXT_DIALOG * scale)
            .into()
    }
}

/// One tab button of a strip or panel: a [`theme::settings_tab`] face
/// carrying a press only when it is neither selected nor in a disabled
/// strip. `pad` is the tab padding `[vertical, horizontal]`, already
/// scaled.
fn tab_button<'a>(
    label: Element<'a, Message>,
    selected: bool,
    pad: [f32; 2],
    press: Option<Message>,
) -> Element<'a, Message> {
    let tab = button(label)
        .padding(pad)
        .style(theme::settings_tab(selected));
    match press {
        Some(message) => tab.on_press(message).into(),
        None => tab.into(),
    }
}

/// A plain tab strip: the one construction behind every frameless
/// settings tab row (the window's top strip, a page's inner strip).
/// Each tab is a [`theme::settings_tab`] button labelled by the
/// caller's element; the selected tab carries no press. With
/// `enabled = false` no tab presses, so a grayed section keeps its
/// selection readable. `pad` is the tab padding `[vertical,
/// horizontal]`, already scaled.
pub fn tab_strip<'a>(
    tabs: Vec<Element<'a, Message>>,
    selected: usize,
    enabled: bool,
    pad: [f32; 2],
    on_select: Rc<dyn Fn(usize) -> Message + 'a>,
) -> Element<'a, Message> {
    let mut strip = row![].spacing(2).align_y(Alignment::Center);
    for (index, label) in tabs.into_iter().enumerate() {
        let press = (enabled && index != selected).then(|| on_select(index));
        strip = strip.push(tab_button(label, index == selected, pad, press));
    }
    strip = strip.push(Space::new().width(Length::Fill));
    strip.width(Length::Fill).into()
}


/// The dialog footer: action buttons right-aligned, in the given order.
/// A settings dialog passes one `Close`; a confirmation pair passes
/// `Cancel` then `OK`.
pub fn footer(
    buttons: Vec<Element<'static, Message>>,
    scale: f32,
) -> Element<'static, Message> {
    let mut r = row![iced::widget::Space::new().width(Length::Fill)]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .width(Length::Fill);
    for b in buttons {
        r = r.push(b);
    }
    r.into()
}

/// The standard dialog header band (GUI-SPEC §16.11): a gray band on
/// top with the dialog name centred horizontally and vertically. The
/// band height is the header text plus the standard vertical padding.
pub fn header(title: &'static str, size: f32) -> Element<'static, Message> {
    container(
        text(title)
            .font(iced::Font::DEFAULT)
            .color(theme::text_primary())
            .size(size)
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .style(theme::menu_header)
    .padding([theme::SPACE_LG, theme::SPACE_XL])
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// A footer guarded by the standard dialog edge distance: the actions
/// stand `theme::DIALOG_EDGE_PAD` from the right and bottom edges.
/// For a dialog body that fills its card to the edges, where no card
/// padding provides the distance.
pub fn guarded_footer(
    buttons: Vec<Element<'static, Message>>,
    scale: f32,
) -> Element<'static, Message> {
    container(footer(buttons, scale))
        .padding(Padding {
            top: 0.0,
            right: theme::DIALOG_EDGE_PAD * scale,
            bottom: theme::DIALOG_EDGE_PAD * scale,
            left: 0.0,
        })
        .width(Length::Fill)
        .into()
}

/// A subsection heading inside a section (GUI-SPEC §16.11 level 3): the
/// secondary colour, italics, two points over the dialog text size. The
/// primary (white) colour is reserved for user-editable content and its
/// labels, so a heading never stands in it.
pub fn subsection(label: impl Into<String>, text_size: f32) -> Element<'static, Message> {
    text(label.into())
        .font(iced::Font {
            style: iced::font::Style::Italic,
            ..iced::Font::DEFAULT
        })
        .color(theme::text_sec())
        .size(text_size + 2.0)
        .into()
}

/// What a [`Body`] last pushed, so the next item gets the spacing the
/// §16.11 law measures from the previous one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Empty,
    SectionHeading,
    SubsectionHeading,
    Row,
}

/// A dialog column under the §16.11 spacing law: the tray settings pages
/// and the Audio Config panel share it. The gap between two stacked rows
/// depends only on their kinds: 1.5 line above a section heading (never
/// above the first), 0.15 below a heading, half a line above a subsection
/// heading after a row, half a line between rows. The column carries no
/// spacing; every gap is an explicit space.
pub struct Body<'a> {
    column: iced::widget::Column<'a, Message>,
    scale: f32,
    size: f32,
    last: Last,
    height: f32,
}

impl<'a> Body<'a> {
    pub fn new(scale: f32) -> Self {
        Self {
            column: column![].spacing(0),
            scale,
            size: theme::TEXT_DIALOG * scale,
            last: Last::Empty,
            height: 0.0,
        }
    }

    pub fn width(mut self, width: Length) -> Self {
        self.column = self.column.width(width);
        self
    }

    fn gap(mut self, em: f32) -> Self {
        self.column = self.column.push(Space::new().height(em * self.size));
        self.height += em * self.size;
        self
    }

    /// The estimated rendered height of the body so far: the same gap
    /// matrix the column applies, with each row counted at the listbox
    /// height (the tallest common row). Used to size the settings
    /// window for its tallest tab; it never undershoots a row.
    pub fn height(&self) -> f32 {
        self.height
    }

    fn row_height(&self) -> f32 {
        self.size * 1.3 + 2.0 * theme::SPACE_SM * self.scale
    }

    /// A section heading: uppercase, secondary colour, no rule line. The
    /// first heading in the column carries no space above it.
    pub fn section(mut self, label: impl Into<String>) -> Self {
        if self.last != Last::Empty {
            self = self.gap(theme::DIALOG_SECTION_GAP_EM);
        }
        self.column = self.column.push(
            text(label.into().to_uppercase())
                .color(theme::text_sec())
                .size(theme::TEXT_DIALOG * self.scale),
        );
        self.height += self.size * 1.3;
        self.last = Last::SectionHeading;
        self
    }

    /// A section heading rendered as a custom row, such as a heading with
    /// an attached action. It takes the same spacing as [`Body::section`].
    pub fn section_row(mut self, heading: Element<'a, Message>) -> Self {
        if self.last != Last::Empty {
            self = self.gap(theme::DIALOG_SECTION_GAP_EM);
        }
        self.column = self.column.push(heading);
        self.height += self.size * 1.3;
        self.last = Last::SectionHeading;
        self
    }

    /// A subsection heading inside a section.
    pub fn subsection(mut self, label: impl Into<String>) -> Self {
        match self.last {
            Last::Empty => {}
            Last::SectionHeading => self = self.gap(theme::DIALOG_SECTION_BELOW_EM),
            Last::SubsectionHeading | Last::Row => {
                self = self.gap(theme::DIALOG_SUBSECTION_GAP_EM)
            }
        }
        self.column = self.column.push(subsection(label, self.size));
        self.height += (self.size + 2.0) * 1.3;
        self.last = Last::SubsectionHeading;
        self
    }

    /// A subsection heading rendered as a custom row (for example with a
    /// tooltip). It takes the same spacing as [`Body::subsection`].
    pub fn subsection_row(mut self, heading: Element<'a, Message>) -> Self {
        match self.last {
            Last::Empty => {}
            Last::SectionHeading => self = self.gap(theme::DIALOG_SECTION_BELOW_EM),
            Last::SubsectionHeading | Last::Row => {
                self = self.gap(theme::DIALOG_SUBSECTION_GAP_EM)
            }
        }
        self.column = self.column.push(heading);
        self.height += (self.size + 2.0) * 1.3;
        self.last = Last::SubsectionHeading;
        self
    }

    /// A row or help line.
    pub fn push(mut self, element: Element<'a, Message>) -> Self {
        let h = self.row_height();
        self.push_height(element, h)
    }

    /// A row whose content spans `lines` text lines (a help paragraph).
    pub fn push_lines(mut self, element: Element<'a, Message>, lines: f32) -> Self {
        let h = lines * self.size * 1.3;
        self.push_height(element, h)
    }

    fn push_height(mut self, element: Element<'a, Message>, h: f32) -> Self {
        match self.last {
            Last::Empty => {}
            Last::SectionHeading | Last::SubsectionHeading => {
                self = self.gap(theme::DIALOG_SECTION_BELOW_EM)
            }
            Last::Row => self = self.gap(theme::DIALOG_ROW_GAP_EM),
        }
        self.column = self.column.push(element);
        self.height += h;
        self.last = Last::Row;
        self
    }

    pub fn into_element(self) -> Element<'a, Message> {
        self.column.into()
    }
}

// ---------------------------------------------------------------------------
// Definition renderer (GUI-SPEC §16.11 levels 3-5, §16.11.1)
//
// One central definition drives every settings dialog: sections of
// rows, each row a label, a primary element, an optional peer element
// in the third stack and optional attached elements hugging the
// primary. Widths come from the rendered font: the first stack is as
// wide as its widest determining label, each stack is as wide as its
// widest entry, and listboxes in one stack share one width.

/// Measure text at a dialog text size in the rendered (default) font.
pub fn text_width(text: &str, text_size: f32) -> f32 {
    use std::collections::HashMap;
    if text.is_empty() {
        return 0.0;
    }
    static CACHE: OnceLock<Mutex<(cosmic_text::FontSystem, HashMap<(u32, String), f32>)>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new((cosmic_text::FontSystem::new(), HashMap::new()))
    });
    let key = (text_size.to_bits(), text.to_string());
    let mut guard = cache.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(width) = guard.1.get(&key) {
        return *width;
    }
    let (font_system, widths) = &mut *guard;
    let mut buffer = cosmic_text::Buffer::new(
        font_system,
        cosmic_text::Metrics::new(text_size, text_size * 1.25),
    );
    buffer.set_size(font_system, None, None);
    buffer.set_text(
        font_system,
        text,
        &cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
        cosmic_text::Shaping::Advanced,
        None,
    );
    buffer.shape_until_scroll(font_system, true);
    let mut width = buffer
        .layout_runs()
        .map(|run| run.line_w)
        .fold(0.0f32, f32::max);
    if width == 0.0 {
        width = text.chars().count() as f32 * text_size * 0.5;
    }
    widths.insert(key, width);
    width
}

/// The closed listbox width for a choice list at a dialog text size:
/// the widest entry measured in the rendered font, plus the chrome
/// constant (GUI-SPEC §16.11.1).
pub fn pick_width(choices: &[String], text_size: f32) -> f32 {
    let longest = choices
        .iter()
        .map(|choice| text_width(choice, text_size))
        .fold(0.0f32, f32::max);
    longest + theme::dialog_pick_chrome(text_size)
}

/// A listbox primary or peer definition.
pub struct PickDef<'a> {
    /// Stable id of this listbox; `Message::DialogPickToggle` opens it.
    pub id: u64,
    pub choices: Vec<String>,
    pub selected: String,
    pub enabled: bool,
    pub on_select: Rc<dyn Fn(String) -> Message + 'a>,
}

/// One primary (or peer) element of a row.
pub enum PrimaryDef<'a> {
    Pick(PickDef<'a>),
    /// A pre-built element with its declared width.
    Elem {
        elem: Element<'a, Message>,
        width: f32,
    },
}

impl<'a> PrimaryDef<'a> {
    fn measured_width(&self, text_size: f32) -> f32 {
        match self {
            PrimaryDef::Pick(pick) => pick_width(&pick.choices, text_size),
            PrimaryDef::Elem { width, .. } => *width,
        }
    }

    /// The primary's height where the definition knows it without
    /// rendering: a listbox's, from its line height and padding.
    /// `None` for a free element.
    fn height_hint(&self, text_size: f32) -> Option<f32> {
        match self {
            PrimaryDef::Pick(_) => Some(
                text_size * 1.3 + 2.0 * theme::SPACE_SM * (text_size / 14.0),
            ),
            PrimaryDef::Elem { .. } => None,
        }
    }

    fn build(
        self,
        width: f32,
        text_size: f32,
        open_pick: Option<u64>,
        window_bottom: f32,
    ) -> Element<'a, Message> {
        match self {
            PrimaryDef::Pick(pick) => MenuPick {
                id: pick.id,
                choices: pick.choices,
                selected: pick.selected,
                width: Length::Fixed(width),
                width_hint: width,
                text_size,
                menu_text_size: text_size,
                enabled: pick.enabled,
                centered: false,
                height: None,
                pending: false,
                wheel_step: true,
                open: pick.enabled && open_pick == Some(pick.id),
                window_bottom,
                on_select: pick.on_select,
            }
            .build(),
            PrimaryDef::Elem { elem, .. } => elem,
        }
    }
}

/// An element subordinate to a primary: a unit, a side-action button
/// or a readout. It hugs the primary and widens no stack.
pub struct Attached<'a> {
    pub elem: Element<'a, Message>,
    pub width: f32,
}

/// What a row carries besides label, peer and attached elements.
pub enum RowPrimary<'a> {
    /// Label in the first stack, primary in the second.
    Field(PrimaryDef<'a>),
    /// Checkbox with box and label together in the first stack.
    Check(Element<'a, Message>),
    /// A full-width row (help text, a table, a radio group already
    /// carrying its label element).
    Full(Element<'a, Message>),
}

/// One settings row.
pub struct RowDef<'a> {
    pub label: Option<String>,
    pub tip: Option<String>,
    pub primary: RowPrimary<'a>,
    pub peer: Option<PrimaryDef<'a>>,
    /// The peer's own label, standing before its control in the
    /// peer stack (a second labelled entry sharing this row). Its
    /// width counts into the peer stack; the control keeps the
    /// peer-stack width law on its own measured width.
    pub peer_label: Option<String>,
    /// Tooltip on the peer label, like `tip` on the primary label.
    pub peer_tip: Option<String>,
    pub attached: Vec<Attached<'a>>,
    /// The primary listbox spans the first and second stacks.
    pub span: bool,
    /// The label stands above the primary, in the second stack.
    pub label_above: bool,
    /// The label takes the grayed colour with its row. A row whose
    /// primary is a disabled listbox dims its label by that alone; an
    /// opaque primary element (its enabled state is not visible to the
    /// renderer) sets this instead.
    pub label_dimmed: bool,
    /// Declared width of a full-width row, for the column width.
    /// Full rows (a table) carry content no stack measures.
    pub full_width: f32,
}

impl<'a> RowDef<'a> {
    pub fn labelled(label: &str, primary: PrimaryDef<'a>) -> Self {
        Self {
            label: Some(label.to_string()),
            tip: None,
            primary: RowPrimary::Field(primary),
            peer: None,
            peer_label: None,
            peer_tip: None,
            attached: Vec::new(),
            span: false,
            label_above: false,
            label_dimmed: false,
            full_width: 0.0,
        }
    }

    pub fn check(elem: Element<'a, Message>) -> Self {
        Self {
            label: None,
            tip: None,
            primary: RowPrimary::Check(elem),
            peer: None,
            peer_label: None,
            peer_tip: None,
            attached: Vec::new(),
            span: false,
            label_above: false,
            label_dimmed: false,
            full_width: 0.0,
        }
    }

    pub fn full(elem: Element<'a, Message>) -> Self {
        Self {
            label: None,
            tip: None,
            primary: RowPrimary::Full(elem),
            peer: None,
            peer_label: None,
            peer_tip: None,
            attached: Vec::new(),
            span: false,
            label_above: false,
            label_dimmed: false,
            full_width: 0.0,
        }
    }

    pub fn tip(mut self, tip: &str) -> Self {
        self.tip = Some(tip.to_string());
        self
    }

    pub fn peer(mut self, peer: PrimaryDef<'a>) -> Self {
        self.peer = Some(peer);
        self
    }

    /// Attach a peer that carries its own label (and optional
    /// tooltip): the label stands before the peer control in the
    /// peer stack, so a second labelled entry can share this row
    /// without losing its label.
    pub fn peer_with_label(
        mut self,
        label: &str,
        peer: PrimaryDef<'a>,
        tip: Option<&str>,
    ) -> Self {
        self.peer_label = Some(label.to_string());
        self.peer_tip = tip.map(str::to_string);
        self.peer = Some(peer);
        self
    }

    pub fn attached(mut self, elem: Element<'a, Message>, width: f32) -> Self {
        self.attached.push(Attached { elem, width });
        self
    }

    pub fn span(mut self) -> Self {
        self.span = true;
        self
    }

    pub fn label_above(mut self) -> Self {
        self.label_above = true;
        self
    }

    /// Dim the label with its grayed row (see [`RowDef::label_dimmed`]).
    pub fn label_dimmed(mut self) -> Self {
        self.label_dimmed = true;
        self
    }

    /// Declare the width of a full-width row so the column is at
    /// least that wide.
    pub fn full_width(mut self, width: f32) -> Self {
        self.full_width = width;
        self
    }
}

/// One item inside a section.
pub enum DialogItem<'a> {
    /// A subsection heading (level 3): italic secondary text, with an
    /// optional short tooltip on the heading.
    Subsection(String, Option<String>),
    /// Explicit extra height in dialog-text line heights: it adds its
    /// height and takes no part in the gap matrix.
    Gap(f32),
    Row(RowDef<'a>),
    /// A row of buttons centred in the second stack.
    Buttons(Vec<Attached<'a>>),
}

/// One section of a dialog definition.
pub struct DialogSection<'a> {
    pub title: Option<String>,
    pub tip: Option<String>,
    pub items: Vec<DialogItem<'a>>,
}

impl<'a> DialogSection<'a> {
    pub fn new(title: &str, items: Vec<DialogItem<'a>>) -> Self {
        Self {
            title: if title.is_empty() {
                None
            } else {
                Some(title.to_string())
            },
            tip: None,
            items,
        }
    }

    pub fn tip(mut self, tip: &str) -> Self {
        self.tip = Some(tip.to_string());
        self
    }
}

struct Stacks {
    label_w: f32,
    main_w: f32,
    /// The widest listbox in the main stack: every main-stack
    /// listbox takes this width (§16.11.1). Spanning listboxes
    /// stand in no single stack and take their own measured width.
    pick_w: f32,
    peer_w: f32,
    /// The widest listbox in the peer stack: every peer listbox
    /// takes this width, whatever wider non-listbox peer stands
    /// in the stack (§16.11.1).
    peer_pick_w: f32,
    has_label: bool,
    has_main: bool,
    has_peer: bool,
    full_w: f32,
}

impl Stacks {
    fn stack_gap(text_size: f32) -> f32 {
        theme::DIALOG_STACK_GAP_EM * text_size
    }

    /// The width a main-stack listbox takes: the widest listbox in
    /// the stack. A spanning listbox takes its own measured width.
    fn pick_build_width(&self, span: bool, own_w: f32) -> f32 {
        if span {
            own_w
        } else {
            self.pick_w.max(own_w)
        }
    }

    /// The width a peer takes: a peer listbox takes the widest
    /// peer listbox's width; any other peer takes the peer stack
    /// width.
    fn peer_build_width(&self, is_pick: bool, own_w: f32) -> f32 {
        if is_pick {
            self.peer_pick_w.max(own_w)
        } else {
            self.peer_w.max(own_w)
        }
    }
}

/// The stack widths one column of sections needs.
fn compute_stacks(sections: &[DialogSection<'_>], text_size: f32) -> Stacks {
    let gap = Stacks::stack_gap(text_size);
    let mut stacks = Stacks {
        label_w: 0.0,
        main_w: 0.0,
        pick_w: 0.0,
        peer_w: 0.0,
        peer_pick_w: 0.0,
        has_label: false,
        has_main: false,
        has_peer: false,
        full_w: 0.0,
    };
    let mut span_needs: Vec<f32> = Vec::new();
    for section in sections {
        for item in &section.items {
            match item {
                DialogItem::Subsection(..) | DialogItem::Gap(_) => {}
                DialogItem::Buttons(buttons) => {
                    let total: f32 = buttons.iter().map(|b| b.width).sum::<f32>()
                        + theme::SPACE_XL * (text_size / 14.0)
                            * buttons.len().saturating_sub(1) as f32;
                    stacks.main_w = stacks.main_w.max(total);
                    stacks.has_main = true;
                }
                DialogItem::Row(row) => {
                    if matches!(row.primary, RowPrimary::Full(_)) {
                        stacks.full_w = stacks.full_w.max(row.full_width);
                        continue;
                    }
                    let RowPrimary::Field(primary) = &row.primary else {
                        continue;
                    };
                    let primary_w = primary.measured_width(text_size);
                    if matches!(primary, PrimaryDef::Pick(_)) && !row.span {
                        stacks.pick_w = stacks.pick_w.max(primary_w);
                    }
                    if row.span {
                        let mut need = primary_w;
                        if row.label_above {
                            if let Some(label) = &row.label {
                                need = need.max(text_width(label, text_size));
                            }
                        }
                        span_needs.push(need);
                        stacks.has_label = true;
                        stacks.has_main = true;
                    } else if row.label_above {
                        if let Some(label) = &row.label {
                            stacks.main_w =
                                stacks.main_w.max(text_width(label, text_size));
                        }
                        stacks.main_w = stacks.main_w.max(primary_w);
                        stacks.has_label = true;
                        stacks.has_main = true;
                    } else {
                        if let Some(label) = &row.label {
                            stacks.label_w =
                                stacks.label_w.max(text_width(label, text_size));
                            stacks.has_label = true;
                        }
                        stacks.main_w = stacks.main_w.max(primary_w);
                        stacks.has_main = true;
                    }
                    if let Some(peer) = &row.peer {
                        let peer_w = peer.measured_width(text_size);
                        // The peer stack carries the peer's label
                        // and its gap too; the listbox width law
                        // below still measures the control alone.
                        let stack_w = match &row.peer_label {
                            Some(label) => peer_w + text_width(label, text_size) + gap,
                            None => peer_w,
                        };
                        stacks.peer_w = stacks.peer_w.max(stack_w);
                        if matches!(peer, PrimaryDef::Pick(_)) {
                            stacks.peer_pick_w = stacks.peer_pick_w.max(peer_w);
                        }
                        stacks.has_peer = true;
                    }
                }
            }
        }
    }
    if !span_needs.is_empty() {
        // A spanning listbox owes the primary stack only the width
        // beyond the first stack and the gap (GUI-SPEC §16.11.1).
        stacks.label_w = stacks.label_w.max(0.29 * text_size);
        for need in span_needs {
            stacks.main_w = stacks.main_w.max(need - stacks.label_w - gap);
        }
    }
    stacks
}

fn render_row<'a>(
    row: RowDef<'a>,
    stacks: &Stacks,
    text_size: f32,
    open_pick: Option<u64>,
    window_bottom: f32,
    first_in_section: bool,
) -> Element<'a, Message> {
    let gap = Stacks::stack_gap(text_size);
    match row.primary {
        RowPrimary::Check(elem) => row![elem].into(),
        RowPrimary::Full(elem) => row![elem].width(Length::Fill).into(),
        RowPrimary::Field(primary) => {
            let span = row.span;
            let label_above = row.label_above;
            // A grayed row dims its label with its control: a disabled
            // listbox primary says so itself, an opaque primary sets
            // label_dimmed at its call site.
            let label_color = if row.label_dimmed
                || matches!(&primary, PrimaryDef::Pick(pick) if !pick.enabled)
            {
                theme::disabled_text()
            } else {
                theme::text_primary()
            };
            let primary_w = primary.measured_width(text_size);
            // The width the primary element itself takes in this row.
            let cell_w = if span {
                stacks.label_w + gap + stacks.main_w
            } else {
                stacks.main_w
            };
            let primary_h = primary.height_hint(text_size);
            // Every listbox in the stack takes the widest listbox's
            // width; a wider non-listbox primary does not stretch
            // it, and the dialog width does not stretch it
            // (§16.11.1). A spanning listbox takes its own width.
            let build_w = if matches!(primary, PrimaryDef::Pick(_)) {
                stacks.pick_build_width(span, primary_w)
            } else {
                cell_w
            };
            let primary_elem = primary.build(build_w, text_size, open_pick, window_bottom);
            let primary_elem = if label_above {
                let label_text = text(row.label.clone().unwrap_or_default())
                    .color(label_color)
                    .size(text_size);
                column![label_text, primary_elem]
                    .spacing(theme::SPACE_SM * (text_size / 14.0))
                    .into()
            } else {
                primary_elem
            };
            let mut group_w = if span {
                cell_w.max(primary_w)
            } else {
                cell_w.max(primary_w)
            };
            let mut cells: Vec<Element<'a, Message>> = Vec::new();
            if !span {
                if stacks.has_label {
                    let label_elem: Element<'a, Message> = match &row.label {
                        Some(label) => {
                            let label_text = text(label.clone())
                                .color(label_color)
                                .size(text_size)
                                .into();
                            let label_elem = match &row.tip {
                                Some(tip) => strip::hint_at(
                                    label_text,
                                    tip.clone(),
                                    text_size / 14.0,
                                    text_size,
                                ),
                                None => label_text,
                            };
                            // The first row under a section heading
                            // keeps the heading's distance to its
                            // label: the label stands at the top of
                            // the row when the element is taller
                            // (§16.11 level 3).
                            if first_in_section && !label_above {
                                if let Some(h) = primary_h {
                                    container(label_elem)
                                        .width(stacks.label_w)
                                        .height(h)
                                        .align_y(Alignment::Start)
                                        .into()
                                } else {
                                    container(label_elem).width(stacks.label_w).into()
                                }
                            } else {
                                container(label_elem).width(stacks.label_w).into()
                            }
                        }
                        None => container(iced::widget::Space::new())
                            .width(stacks.label_w)
                            .into(),
                    };
                    cells.push(label_elem);
                    cells.push(Space_width(gap));
                }
            }
            cells.push(primary_elem);
            for attached in row.attached {
                group_w += gap + attached.width;
                cells.push(Space_width(gap));
                cells.push(attached.elem);
            }
            if let Some(peer) = row.peer {
                let peer_w = peer.measured_width(text_size);
                let base = if span {
                    stacks.label_w + gap + stacks.main_w
                } else {
                    stacks.main_w
                };
                let spacer = (base - group_w).max(0.0) + gap;
                cells.push(Space_width(spacer));
                if let Some(peer_label) = row.peer_label.clone() {
                    let peer_label_color =
                        if matches!(&peer, PrimaryDef::Pick(pick) if !pick.enabled) {
                            theme::disabled_text()
                        } else {
                            theme::text_primary()
                        };
                    let peer_label_elem: Element<'a, Message> =
                        text(peer_label).color(peer_label_color).size(text_size).into();
                    let peer_label_elem = match &row.peer_tip {
                        Some(tip) => strip::hint_at(
                            peer_label_elem,
                            tip.clone(),
                            text_size / 14.0,
                            text_size,
                        ),
                        None => peer_label_elem,
                    };
                    cells.push(peer_label_elem);
                    cells.push(Space_width(gap));
                }
                let is_pick = matches!(peer, PrimaryDef::Pick(_));
                cells.push(peer.build(
                    stacks.peer_build_width(is_pick, peer_w),
                    text_size,
                    open_pick,
                    window_bottom,
                ));
            }
            let mut r = row![];
            for cell in cells {
                r = r.push(cell);
            }
            r.align_y(Alignment::Center).into()
        }
    }
}

fn Space_width(width: f32) -> Element<'static, Message> {
    iced::widget::Space::new().width(width).into()
}

/// The content width one column of sections needs, without
/// rendering it: present stacks plus the gaps between them.
pub fn sections_width(sections: &[DialogSection<'_>], text_size: f32) -> f32 {
    let stacks = compute_stacks(sections, text_size);
    stacks_width(&stacks, text_size)
}

fn stacks_width(stacks: &Stacks, text_size: f32) -> f32 {
    let gap = Stacks::stack_gap(text_size);
    let mut content_w = 0.0f32;
    if stacks.has_label {
        content_w += stacks.label_w;
    }
    if stacks.has_main {
        content_w += (if content_w > 0.0 { gap } else { 0.0 }) + stacks.main_w;
    }
    if stacks.has_peer {
        content_w += gap + stacks.peer_w;
    }
    content_w.max(stacks.full_w)
}

/// The height one column of a dialog definition renders at: the same
/// §16.11 gap matrix `render_dialog` applies, with the row heights the
/// rows render at. A row whose primary carries no height hint takes the
/// listbox height (the tallest common row), so the estimate never
/// undershoots a pick or text-input row. Used to size the settings
/// window for its tallest tab.
pub fn sections_height(sections: &[DialogSection<'_>], text_size: f32) -> f32 {
    #[derive(Clone, Copy, PartialEq)]
    enum Prev {
        None,
        Section,
        Subsection,
        Row,
    }
    let f = text_size / 14.0;
    let line = text_size * 1.3;
    let pick_h = text_size * 1.3 + 2.0 * theme::SPACE_SM * f;
    let mut height = 0.0f32;
    let mut prev = Prev::None;
    for section in sections {
        if let Some(title) = &section.title {
            if !title.is_empty() {
                if prev != Prev::None {
                    height += theme::DIALOG_SECTION_GAP_EM * text_size;
                }
                height += line;
                prev = Prev::Section;
            }
        }
        for item in &section.items {
            let gap = match prev {
                Prev::None => 0.0,
                Prev::Section => theme::DIALOG_SECTION_BELOW_EM * text_size,
                Prev::Subsection => match item {
                    DialogItem::Gap(_) => 0.0,
                    DialogItem::Subsection(..) => theme::DIALOG_SUBSECTION_GAP_EM * text_size,
                    _ => theme::DIALOG_SECTION_BELOW_EM * text_size,
                },
                Prev::Row => match item {
                    DialogItem::Gap(_) => 0.0,
                    DialogItem::Subsection(..) => theme::DIALOG_SUBSECTION_GAP_EM * text_size,
                    _ => theme::DIALOG_ROW_GAP_EM * text_size,
                },
            };
            height += gap;
            match item {
                DialogItem::Gap(em) => {
                    height += em * text_size;
                }
                DialogItem::Subsection(..) => {
                    height += (text_size + 2.0) * 1.3;
                    prev = Prev::Subsection;
                }
                DialogItem::Buttons(_) => {
                    height += pick_h;
                    prev = Prev::Row;
                }
                DialogItem::Row(row) => {
                    let row_h = match &row.primary {
                        RowPrimary::Field(primary) => {
                            let h = primary.height_hint(text_size).unwrap_or(pick_h);
                            if row.label_above {
                                h + line + theme::SPACE_SM * f
                            } else {
                                h
                            }
                        }
                        RowPrimary::Check(_) => pick_h,
                        RowPrimary::Full(_) => pick_h,
                    };
                    height += row_h;
                    prev = Prev::Row;
                }
            }
        }
    }
    height
}

/// Render one column of a dialog definition: sections of rows at one
/// dialog text size. Returns the body and its content width.
/// `window_bottom` is the window's bottom edge in surface
/// coordinates (the window height, or infinity while unknown):
/// an open listbox menu extends to it, not merely to the bottom
/// of the scroller the listbox stands in, whose viewport is
/// clipped to the dialog body (GUI-SPEC §16.11.1).
pub fn render_dialog<'a>(
    sections: Vec<DialogSection<'a>>,
    text_size: f32,
    open_pick: Option<u64>,
    window_bottom: f32,
) -> (Element<'a, Message>, f32) {
    let stacks = compute_stacks(&sections, text_size);
    let gap = Stacks::stack_gap(text_size);
    let content_w = stacks_width(&stacks, text_size);
    let mut body = column![].spacing(0.0).width(Length::Shrink);
    // The gap before each item comes from the §16.11 matrix: it depends
    // only on the previous item's kind and the next item's kind. A
    // heading gap is one gap, never the below-space plus a row space.
    #[derive(Clone, Copy, PartialEq)]
    enum Prev {
        None,
        Section,
        Subsection,
        Row,
    }
    let mut prev = Prev::None;
    for section in sections {
        let DialogSection { title, tip, items } = section;
        let mut section_started = false;
        if let Some(title) = &title {
            if !title.is_empty() {
                if prev != Prev::None {
                    body = body.push(Space_height(theme::DIALOG_SECTION_GAP_EM * text_size));
                }
                let mut heading: Element<'a, Message> = text(title.to_uppercase())
                    .color(theme::text_sec())
                    .size(text_size)
                    .into();
                if let Some(tip) = &tip {
                    heading = strip::hint_at(
                        heading,
                        tip.clone(),
                        text_size / 14.0,
                        text_size,
                    );
                }
                body = body.push(heading);
                prev = Prev::Section;
                section_started = true;
            }
        }
        let mut started_items = false;
        for item in items {
            match item {
                DialogItem::Gap(em) => {
                    body = body.push(Space_height(em * text_size));
                    started_items = true;
                }
                DialogItem::Subsection(title, tip) => {
                    let gap = match prev {
                        Prev::None => 0.0,
                        Prev::Section => theme::DIALOG_SECTION_BELOW_EM,
                        Prev::Subsection | Prev::Row => theme::DIALOG_SUBSECTION_GAP_EM,
                    };
                    if gap > 0.0 {
                        body = body.push(Space_height(gap * text_size));
                    }
                    let mut heading = subsection(title, text_size);
                    if let Some(tip) = tip {
                        heading = strip::hint_at(
                            heading,
                            tip,
                            text_size / 14.0,
                            text_size,
                        );
                    }
                    body = body.push(heading);
                    prev = Prev::Subsection;
                    started_items = true;
                }
                DialogItem::Buttons(buttons) => {
                    let gap = match prev {
                        Prev::None => 0.0,
                        Prev::Section | Prev::Subsection => theme::DIALOG_SECTION_BELOW_EM,
                        Prev::Row => theme::DIALOG_ROW_GAP_EM,
                    };
                    if gap > 0.0 {
                        body = body.push(Space_height(gap * text_size));
                    }
                    let mut brow = row![
                        Space_width(stacks.label_w + gap),
                        container({
                            let mut inner = row![]
                                .spacing(theme::SPACE_XL * (text_size / 14.0))
                                .align_y(Alignment::Center);
                            for button in buttons {
                                inner = inner.push(button.elem);
                            }
                            inner
                        })
                        .width(stacks.main_w)
                        .align_x(Alignment::Center),
                    ]
                    .align_y(Alignment::Center);
                    let _ = &mut brow;
                    body = body.push(brow);
                    prev = Prev::Row;
                    started_items = true;
                }
                DialogItem::Row(row) => {
                    let gap = match prev {
                        Prev::None => 0.0,
                        Prev::Section | Prev::Subsection => theme::DIALOG_SECTION_BELOW_EM,
                        Prev::Row => theme::DIALOG_ROW_GAP_EM,
                    };
                    if gap > 0.0 {
                        body = body.push(Space_height(gap * text_size));
                    }
                    let first_in_section = section_started && !started_items;
                    body = body.push(render_row(row, &stacks, text_size, open_pick, window_bottom, first_in_section));
                    prev = Prev::Row;
                    started_items = true;
                }
            }
        }
    }
    (body.into(), content_w)
}

fn Space_height(height: f32) -> Element<'static, Message> {
    iced::widget::Space::new().height(height).into()
}

// ---------------------------------------------------------------------------
// The definition-dialog listbox (GUI-SPEC §16.11.1)
//
// A closed listbox: the selected entry and a handle. Open, it shows
// its menu downward from the closed box, at the closed box's width,
// extending to the window bottom edge and scrolling inside itself.
// It never opens upward.

/// The one picker widget: a closed field showing the selected
/// entry, opening the central menu card (`widgets::menu`) below it.
/// Every list-alike selector in the app is this widget — the
/// settings-dialog listboxes, the device-panel fields, the channel
/// panels' reference picks, the Quick view pickers and the FX type
/// picks — so the face, the wheel law, the open/close state and the
/// menu itself have one construction. The open state is the pick id
/// in the application state (`TotalControl::open_pick`); the widget
/// state holds the open menu's tree, diffed afresh against the
/// current menu content each time the overlay is built, as the
/// stock pick-list menu does, so the menu's scrollable state
/// persists across frames.
pub struct DialogPick<'a> {
    id: u64,
    choices: Vec<String>,
    selected: String,
    width: Length,
    /// The width the field reports where its `Length` cannot: a
    /// `Fill` field's intrinsic width, and the width the dialog
    /// stack measuring laws assume.
    width_hint: f32,
    text_size: f32,
    /// The menu card's glyph size: the font setting of the window
    /// the picker stands in, whatever the face's size is (the
    /// `widgets::menu` law: menu text follows the font setting,
    /// never the surface zoom).
    menu_text_size: f32,
    enabled: bool,
    /// Centre the selected entry in the field (the mixer-surface
    /// fields: slideout reference picks, Quick pickers, FX type
    /// picks) instead of the dialog listboxes' left alignment.
    centered: bool,
    /// A fixed field height, where the surface's button law sets
    /// one (the slideout button height, the FX type-row height);
    /// `None` derives it from the text line and padding.
    height_override: Option<f32>,
    /// Show the selected entry in the pending colour while its
    /// change is still being applied by the unit.
    pending: bool,
    /// Wheel over the closed field steps the selection (the
    /// settings-dialog law). Mixer-surface fields leave it off so
    /// the wheel keeps scrolling the page beneath them.
    wheel_step: bool,
    open: bool,
    on_select: Rc<dyn Fn(String) -> Message + 'a>,
    /// The window's bottom edge in surface coordinates, or
    /// infinity while unknown. The open menu extends to it.
    window_bottom: f32,
}

/// One picker field, as its callers state it: the choices, the
/// selected entry, the face and menu text sizes, the field width
/// and height laws, and the select message per entry. The caller
/// owns the open state (`open_pick == Some(id)`) and the window
/// bottom, exactly as the dialog stack states them for its
/// listboxes.
pub struct MenuPick<'a> {
    pub id: u64,
    pub choices: Vec<String>,
    pub selected: String,
    pub width: Length,
    pub width_hint: f32,
    pub text_size: f32,
    pub menu_text_size: f32,
    pub enabled: bool,
    pub centered: bool,
    pub height: Option<f32>,
    pub pending: bool,
    pub wheel_step: bool,
    pub open: bool,
    pub window_bottom: f32,
    pub on_select: Rc<dyn Fn(String) -> Message + 'a>,
}

impl<'a> MenuPick<'a> {
    pub fn build(self) -> Element<'a, Message> {
        Element::new(DialogPick {
            id: self.id,
            choices: self.choices,
            selected: self.selected,
            width: self.width,
            width_hint: self.width_hint,
            text_size: self.text_size,
            menu_text_size: self.menu_text_size,
            enabled: self.enabled,
            centered: self.centered,
            height_override: self.height,
            pending: self.pending,
            wheel_step: self.wheel_step,
            open: self.open,
            on_select: self.on_select,
            window_bottom: self.window_bottom,
        })
    }
}

impl<'a> DialogPick<'a> {
    fn pad_x(&self) -> f32 {
        theme::DIALOG_PICK_PAD_EM * self.text_size
    }

    fn pad_y(&self) -> f32 {
        theme::SPACE_SM * (self.text_size / 14.0)
    }

    fn line_height(&self) -> f32 {
        self.text_size * 1.3
    }

    fn height(&self) -> f32 {
        self.height_override
            .unwrap_or_else(|| self.line_height() + 2.0 * self.pad_y())
    }
}

/// Wheel conversion for a closed listbox: one line per notch, forty
/// pixels per notch (the crosspoint/fader conversion).
fn wheel_notches(delta: mouse::ScrollDelta) -> f32 {
    match delta {
        mouse::ScrollDelta::Lines { y, .. } => y,
        mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
    }
}

/// Accumulate wheel notches and return whole steps downward: wheel
/// down (negative notches) steps to the next entry, wheel up to the
/// previous one. A sub-notch trackpad remainder carries over.
fn wheel_steps_down(accum: f32, notches: f32) -> (f32, i32) {
    let total = accum + notches;
    let whole = total.trunc();
    (total - whole, -(whole as i32))
}

/// The index reached by stepping `steps_down` entries from
/// `current`, clamped to the entry range (no wrap).
fn stepped_index(current: usize, len: usize, steps_down: i32) -> usize {
    if len == 0 {
        return current;
    }
    (current as i32 + steps_down).clamp(0, len as i32 - 1) as usize
}

/// The pick's widget state: the persistent tree of its open menu.
struct PickState {
    overlay_tree: Tree,
    /// Sub-notch wheel remainder for scroll-to-change on the closed
    /// listbox.
    wheel_accum: f32,
}

impl Widget<Message, iced::Theme, iced::Renderer> for DialogPick<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<PickState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(PickState {
            overlay_tree: Tree::empty(),
            wheel_accum: 0.0,
        })
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: Length::Shrink,
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let intrinsic = Size::new(self.width_hint, self.height());
        layout::Node::new(limits.resolve(self.width, Length::Shrink, intrinsic))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &iced::advanced::renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let hovered = self.enabled && cursor.is_over(bounds);
        let border_color = if !self.enabled {
            theme::border()
        } else if self.open || hovered {
            theme::FADER
        } else {
            theme::border()
        };
        renderer.fill_quad(
            core_renderer::Quad {
                bounds,
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: theme::RADIUS_SM.into(),
                },
                ..core_renderer::Quad::default()
            },
            Background::Color(theme::surface()),
        );
        let text_color = if self.pending {
            theme::ysim()
        } else if self.enabled {
            theme::text_primary()
        } else {
            theme::disabled_text()
        };
        let handle_color = if self.enabled {
            theme::text_sec()
        } else {
            theme::disabled_text()
        };
        let font = iced::Font::DEFAULT;
        // A centred field centres its entry between the two pads;
        // the handle keeps the right pad. A left field starts at
        // the left pad, as the dialog listboxes always have.
        // `fill_text` treats the position as the alignment anchor
        // (centre alignment starts half the text width left of
        // it), so a centred field anchors at the field's centre —
        // anchoring at the left pad would draw the entry half its
        // width to the left, over whatever stands before the field.
        let (text_bounds_w, text_x, text_align) = if self.centered {
            (
                (bounds.width - 2.0 * self.pad_x()).max(0.0),
                bounds.center_x(),
                core_text::Alignment::Center,
            )
        } else {
            (
                (bounds.width - self.pad_x()).max(0.0),
                bounds.x + self.pad_x(),
                core_text::Alignment::Default,
            )
        };
        renderer.fill_text(
            CoreText {
                content: self.selected.clone(),
                bounds: Size::new(text_bounds_w, self.line_height()),
                size: iced::Pixels(self.text_size),
                line_height: core_text::LineHeight::default(),
                font,
                align_x: text_align,
                align_y: iced::alignment::Vertical::Center,
                shaping: core_text::Shaping::Basic,
                wrapping: core_text::Wrapping::default(),
            },
            Point::new(text_x, bounds.center_y()),
            text_color,
            *viewport,
        );
        renderer.fill_text(
            CoreText {
                content: <iced::Renderer as core_text::Renderer>::ARROW_DOWN_ICON.to_string(),
                bounds: Size::new(bounds.width, self.line_height()),
                size: iced::Pixels(self.text_size),
                line_height: core_text::LineHeight::default(),
                font: <iced::Renderer as core_text::Renderer>::ICON_FONT,
                align_x: core_text::Alignment::Right,
                align_y: iced::alignment::Vertical::Center,
                shaping: core_text::Shaping::Basic,
                wrapping: core_text::Wrapping::default(),
            },
            Point::new(bounds.x + bounds.width - self.pad_x(), bounds.center_y()),
            handle_color,
            *viewport,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if !self.enabled {
            return;
        }
        // Scrolling a closed listbox changes its option (GUI-SPEC
        // §16.11.1): the wheel steps the selection through the same
        // select message the open menu publishes, clamped at the
        // ends, and the dialog does not scroll. The open menu
        // scrolls inside itself instead.
        if let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event {
            if !self.wheel_step || self.open || !cursor.is_over(layout.bounds()) {
                return;
            }
            shell.capture_event();
            let steps_down = {
                let state = tree.state.downcast_mut::<PickState>();
                let (accum, steps) =
                    wheel_steps_down(state.wheel_accum, wheel_notches(*delta));
                state.wheel_accum = accum;
                steps
            };
            if steps_down == 0 || self.choices.is_empty() {
                return;
            }
            let Some(current) = self.choices.iter().position(|c| c == &self.selected)
            else {
                return;
            };
            let next = stepped_index(current, self.choices.len(), steps_down);
            if next != current {
                shell.publish((self.on_select)(self.choices[next].clone()));
            }
            return;
        }
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        );
        if pressed && (cursor.is_over(layout.bounds()) || self.open) {
            shell.publish(Message::DialogPickToggle(self.id));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.enabled && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !self.open || !self.enabled || self.choices.is_empty() {
            return None;
        }
        let bounds = layout.bounds();
        let anchor = Rectangle {
            x: bounds.x + translation.x,
            y: bounds.y + translation.y,
            width: bounds.width,
            height: bounds.height,
        };
        // The menu extends to the window bottom edge. The
        // `viewport` a pick inside a scroller receives is clipped
        // to the scroller, so it would stop the menu at the dialog
        // body's bottom edge and show a scrollbar while the window
        // still has room below the dialog.
        let viewport_below = viewport.y + viewport.height - (anchor.y + anchor.height);
        let space_below = if self.window_bottom.is_finite() {
            (self.window_bottom - (anchor.y + anchor.height)).max(1.0)
        } else {
            viewport_below.max(1.0)
        };
        // The open menu is the central menu card, at the font
        // setting's size, its width measured from its widest entry
        // like every other menu's. It extends to the window bottom
        // edge and scrolls inside itself past that.
        let menu_scale = self.menu_text_size / theme::DIALOG_TEXT_DEFAULT;
        let card_pad = super::menu::card_padding(menu_scale);
        let full_inner =
            self.choices.len() as f32 * super::menu::item_height(self.menu_text_size, menu_scale);
        let avail_inner =
            (space_below - 2.0 * card_pad).max(super::menu::item_height(self.menu_text_size, menu_scale));
        let menu_height = (full_inner > avail_inner).then_some(avail_inner);
        let selected_idx = self.choices.iter().position(|c| c == &self.selected);
        // The card's content width is the central menu law's:
        // widest entry plus item padding and slack
        // (`menu::menu_card`), so this card and every other menu
        // card measure alike. The items themselves are drawn by
        // `PickerList`, not by button widgets: a button's face
        // status is set only in its `update`, and overlay content
        // is rebuilt fresh at draw time, after that frame's update
        // phase, so button items here would always draw in the
        // disabled face. `PickerList` draws the same faces from
        // its own tree state instead.
        let widest = self
            .choices
            .iter()
            .map(|choice| text_width(choice, self.menu_text_size))
            .fold(0.0f32, f32::max);
        let content_w = widest + 3.0 * theme::SPACE_MD * menu_scale;
        let list = PickerList {
            choices: self.choices.clone(),
            selected_idx,
            on_select: self.on_select.clone(),
            text_size: self.menu_text_size,
            scale: menu_scale,
            content_w,
        };
        let inner: Element<'b, Message> = match menu_height {
            Some(height) => scrollable(Element::new(list))
                .direction(scrollable::Direction::Vertical(theme::hidden_scrollbar()))
                .style(theme::scrollable)
                .width(Length::Fixed(content_w))
                .height(Length::Fixed(height))
                .into(),
            None => Element::new(list),
        };
        let card_w = content_w + 2.0 * card_pad;
        let content: Element<'b, Message> = container(inner)
            .style(theme::dialog)
            .padding(card_pad)
            .into();
        let state = tree.state.downcast_mut::<PickState>();
        state.overlay_tree.diff(content.as_widget());
        Some(overlay::Element::new(Box::new(PickOverlay {
            content,
            tree: &mut state.overlay_tree,
            position: Point::new(anchor.x, anchor.y + anchor.height),
            width: card_w,
            field_width: anchor.width,
            max_height: space_below,
        })))
    }
}

/// The open picker menu: the central menu card placed below its
/// closed field, clamped to the space to the window bottom edge.
/// `width` is the card's own measured width; `field_width` is the
/// closed field's, for the right-edge flip law below.
struct PickOverlay<'a> {
    content: Element<'a, Message>,
    tree: &'a mut Tree,
    position: Point,
    width: f32,
    field_width: f32,
    max_height: f32,
}

impl Overlay<Message, iced::Theme, iced::Renderer> for PickOverlay<'_> {
    fn layout(
        &mut self,
        renderer: &iced::Renderer,
        bounds: Size,
    ) -> layout::Node {
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(self.width.min(bounds.width), self.max_height),
        )
        .width(Length::Fixed(self.width));
        let mut node = self
            .content
            .as_widget_mut()
            .layout(&mut self.tree, renderer, &limits);
        // The generic menu law: a menu with no room to the right keeps
        // its width and right-aligns its right edge with the field's
        // right edge, instead of running past the window edge.
        let size = node.size();
        let x = if self.position.x + size.width <= bounds.width {
            self.position.x
        } else {
            (self.position.x + self.field_width - size.width)
                .clamp(0.0, (bounds.width - size.width).max(0.0))
        };
        node.move_to(Point::new(x, self.position.y))
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        // `layout` is the content's own node: `layout` above returns
        // the content layout moved to the menu position, with no
        // wrapper node of our own. Forward it directly. Forwarding
        // its first child instead shifts every widget's layout one
        // level down, and leaf widgets then unwrap a missing child.
        let bounds = layout.bounds();
        self.content.as_widget().draw(
            &self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &bounds,
        );
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let bounds = layout.bounds();
        self.content.as_widget_mut().update(
            &mut self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &bounds,
        );
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        self.content.as_widget().mouse_interaction(
            &self.tree,
            layout,
            cursor,
            &bounds,
            renderer,
        )
    }
}

/// The picker menu's item list: one row per choice, drawn and
/// hit-tested by the widget itself, with the central menu card's
/// faces (`theme::menu_item_button` — the hover and selected law
/// every menu shares) taken from the face status the widget
/// computes from its own hover state. Button widgets cannot be
/// used here: their face status is set only during `update`, and
/// overlay content is rebuilt fresh in `overlay()` at draw time,
/// after the frame's update phase, so every button item would
/// draw with no status — the disabled face — even though its
/// press still worked. Rows publish the select message on press.
struct PickerList<'a> {
    choices: Vec<String>,
    selected_idx: Option<usize>,
    on_select: Rc<dyn Fn(String) -> Message + 'a>,
    text_size: f32,
    /// The menu's padding scale: `text_size / DIALOG_TEXT_DEFAULT`.
    scale: f32,
    /// The list's content width: the widest entry plus item
    /// padding and slack (the `menu_card` width law).
    content_w: f32,
}

#[derive(Default)]
struct PickerListState {
    hovered: Option<usize>,
}

impl<'a> PickerList<'a> {
    fn item_h(&self) -> f32 {
        super::menu::item_height(self.text_size, self.scale)
    }

    fn pad_x(&self) -> f32 {
        theme::SPACE_MD * self.scale
    }

    /// The item at a window position, if it stands over the list.
    fn item_at(&self, bounds: Rectangle, pos: Point) -> Option<usize> {
        if pos.x < bounds.x
            || pos.x >= bounds.x + bounds.width
            || pos.y < bounds.y
            || pos.y >= bounds.y + bounds.height
        {
            return None;
        }
        let idx = ((pos.y - bounds.y) / self.item_h()) as usize;
        (idx < self.choices.len()).then_some(idx)
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for PickerList<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<PickerListState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(PickerListState::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fixed(self.content_w),
            height: Length::Shrink,
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let intrinsic = Size::new(
            self.content_w,
            self.choices.len() as f32 * self.item_h(),
        );
        layout::Node::new(limits.resolve(
            Length::Fixed(self.content_w),
            Length::Shrink,
            intrinsic,
        ))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        _style: &iced::advanced::renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let hovered = tree.state.downcast_ref::<PickerListState>().hovered;
        let item_h = self.item_h();
        let pad_x = self.pad_x();
        let font = iced::Font::DEFAULT;
        for (index, choice) in self.choices.iter().enumerate() {
            let row_y = bounds.y + index as f32 * item_h;
            let status = if hovered == Some(index) {
                button::Status::Hovered
            } else {
                button::Status::Active
            };
            let style = theme::menu_item_button(self.selected_idx == Some(index))(
                theme, status,
            );
            renderer.fill_quad(
                core_renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y: row_y,
                        width: bounds.width,
                        height: item_h,
                    },
                    border: Border {
                        radius: theme::RADIUS_SM.into(),
                        ..Border::default()
                    },
                    ..core_renderer::Quad::default()
                },
                style
                    .background
                    .unwrap_or(Background::Color(Color::TRANSPARENT)),
            );
            renderer.fill_text(
                CoreText {
                    content: choice.clone(),
                    bounds: Size::new(
                        (bounds.width - 2.0 * pad_x).max(0.0),
                        self.text_size * 1.3,
                    ),
                    size: iced::Pixels(self.text_size),
                    line_height: core_text::LineHeight::default(),
                    font,
                    align_x: core_text::Alignment::Default,
                    align_y: iced::alignment::Vertical::Center,
                    shaping: core_text::Shaping::Basic,
                    wrapping: core_text::Wrapping::None,
                },
                Point::new(bounds.x + pad_x, row_y + item_h / 2.0),
                style.text_color,
                *viewport,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let Some(pos) = cursor.position() else {
                    return;
                };
                let at = self.item_at(bounds, pos);
                let state = tree.state.downcast_mut::<PickerListState>();
                if state.hovered != at {
                    state.hovered = at;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(pos) = cursor.position() else {
                    return;
                };
                if let Some(idx) = self.item_at(bounds, pos) {
                    shell.publish((self.on_select)(self.choices[idx].clone()));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        match cursor.position() {
            Some(pos) if self.item_at(layout.bounds(), pos).is_some() => {
                mouse::Interaction::Pointer
            }
            _ => mouse::Interaction::default(),
        }
    }
}

/// A modal dialog surface (GUI-SPEC §17.2): the content keeps every
/// event it handles, and any mouse press, release or wheel event —
/// and any touch event — over the surface is then captured, so no
/// click or scroll reaches the page beneath the dialog. Stock
/// `opaque` captures presses only; releases and wheel events pass
/// it and can still reach the mixer under a dialog.
pub fn modal_surface<'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    struct ModalSurface<'a> {
        content: Element<'a, Message>,
    }

    impl<'a> Widget<Message, iced::Theme, iced::Renderer> for ModalSurface<'a> {
        fn tag(&self) -> iced::advanced::widget::tree::Tag {
            self.content.as_widget().tag()
        }

        fn state(&self) -> iced::advanced::widget::tree::State {
            self.content.as_widget().state()
        }

        fn children(&self) -> Vec<Tree> {
            self.content.as_widget().children()
        }

        fn diff(&self, tree: &mut Tree) {
            self.content.as_widget().diff(tree);
        }

        fn size(&self) -> Size<Length> {
            self.content.as_widget().size()
        }

        fn layout(
            &mut self,
            tree: &mut Tree,
            renderer: &iced::Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            self.content.as_widget_mut().layout(tree, renderer, limits)
        }

        fn draw(
            &self,
            tree: &Tree,
            renderer: &mut iced::Renderer,
            theme: &iced::Theme,
            style: &iced::advanced::renderer::Style,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
        ) {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }

        fn operate(
            &mut self,
            tree: &mut Tree,
            layout: Layout<'_>,
            renderer: &iced::Renderer,
            operation: &mut dyn iced::advanced::widget::operation::Operation,
        ) {
            self.content
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }

        fn update(
            &mut self,
            tree: &mut Tree,
            event: &Event,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            renderer: &iced::Renderer,
            clipboard: &mut dyn Clipboard,
            shell: &mut Shell<'_, Message>,
            viewport: &Rectangle,
        ) {
            self.content.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
            let pointer_event = matches!(
                event,
                Event::Mouse(
                    mouse::Event::ButtonPressed(_)
                        | mouse::Event::ButtonReleased(_)
                        | mouse::Event::WheelScrolled { .. }
                ) | Event::Touch(_)
            );
            if pointer_event && cursor.is_over(layout.bounds()) {
                shell.capture_event();
            }
        }

        fn mouse_interaction(
            &self,
            tree: &Tree,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
            renderer: &iced::Renderer,
        ) -> mouse::Interaction {
            let interaction = self
                .content
                .as_widget()
                .mouse_interaction(tree, layout, cursor, viewport, renderer);
            if interaction == mouse::Interaction::None && cursor.is_over(layout.bounds()) {
                mouse::Interaction::Idle
            } else {
                interaction
            }
        }

        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut Tree,
            layout: Layout<'b>,
            renderer: &iced::Renderer,
            viewport: &Rectangle,
            translation: Vector,
        ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
            self.content
                .as_widget_mut()
                .overlay(tree, layout, renderer, viewport, translation)
        }
    }

    Element::new(ModalSurface {
        content: content.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_down_steps_to_the_next_entry_and_up_to_the_previous() {
        // One notch down (negative lines) is one step down; one
        // notch up is one step up.
        let (_, down) = wheel_steps_down(0.0, -1.0);
        assert_eq!(down, 1);
        let (_, up) = wheel_steps_down(0.0, 1.0);
        assert_eq!(up, -1);
        assert_eq!(stepped_index(1, 4, down), 2);
        assert_eq!(stepped_index(1, 4, up), 0);
    }

    #[test]
    fn wheel_steps_clamp_at_the_ends_without_wrapping() {
        assert_eq!(stepped_index(0, 4, -1), 0);
        assert_eq!(stepped_index(3, 4, 1), 3);
        assert_eq!(stepped_index(3, 4, 9), 3);
        assert_eq!(stepped_index(0, 4, -9), 0);
        assert_eq!(stepped_index(2, 0, 1), 2);
    }

    #[test]
    fn pixel_wheel_accumulates_to_whole_steps() {
        // Trackpad pixels are fortieths of a notch per event and
        // carry over until a whole step is reached.
        let mut accum = 0.0;
        let mut steps = 0;
        for _ in 0..4 {
            let (a, s) = wheel_steps_down(
                accum,
                wheel_notches(mouse::ScrollDelta::Pixels { x: 0.0, y: -10.0 }),
            );
            accum = a;
            steps += s;
        }
        assert_eq!(steps, 1);
        // A multi-notch line wheel steps by the whole notches.
        let (_, s) = wheel_steps_down(
            0.0,
            wheel_notches(mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 }),
        );
        assert_eq!(s, 3);
    }

    fn test_pick(id: u64, choices: &[&str]) -> PrimaryDef<'static> {
        PrimaryDef::Pick(PickDef {
            id,
            choices: choices.iter().map(|c| c.to_string()).collect(),
            selected: choices[0].to_string(),
            enabled: true,
            on_select: Rc::new(move |_| Message::DialogPickToggle(id)),
        })
    }

    fn pw(choices: &[&str]) -> f32 {
        pick_width(
            &choices.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
            14.0,
        )
    }

    #[test]
    fn main_stack_listboxes_take_the_widest_listbox_width_not_the_stack_width() {
        // A wider non-listbox primary widens the stack and the
        // dialog, never the listboxes (§16.11.1).
        let sections = vec![DialogSection::new(
            "S",
            vec![
                DialogItem::Row(RowDef::labelled("A", test_pick(1, &["x"]))),
                DialogItem::Row(RowDef::labelled(
                    "B",
                    PrimaryDef::Elem {
                        elem: iced::widget::Space::new().into(),
                        width: 300.0,
                    },
                )),
                DialogItem::Row(RowDef::labelled(
                    "C",
                    test_pick(2, &["a much longer entry"]),
                )),
            ],
        )];
        let stacks = compute_stacks(&sections, 14.0);
        assert_eq!(stacks.main_w, 300.0);
        assert_eq!(stacks.pick_w, pw(&["a much longer entry"]));
        assert_eq!(stacks.pick_build_width(false, pw(&["x"])), stacks.pick_w);
        assert!(
            stacks.pick_build_width(false, pw(&["x"])) < stacks.main_w,
            "the listbox does not scale to the dialog width"
        );
    }

    #[test]
    fn a_spanning_listbox_takes_its_own_width_and_does_not_widen_the_stack_pick() {
        let sections = vec![DialogSection::new(
            "S",
            vec![
                DialogItem::Row(RowDef::labelled("A", test_pick(1, &["x"]))),
                DialogItem::Row(
                    RowDef::labelled("", test_pick(2, &["a much longer spanning entry"]))
                        .span(),
                ),
            ],
        )];
        let stacks = compute_stacks(&sections, 14.0);
        assert_eq!(stacks.pick_w, pw(&["x"]));
        assert_eq!(
            stacks.pick_build_width(true, pw(&["a much longer spanning entry"])),
            pw(&["a much longer spanning entry"])
        );
    }

    #[test]
    fn peer_listboxes_take_the_widest_peer_listbox_width() {
        // A wider non-listbox peer widens the peer stack, never
        // the peer listboxes.
        let sections = vec![DialogSection::new(
            "S",
            vec![
                DialogItem::Row(
                    RowDef::labelled("A", test_pick(1, &["x"]))
                        .peer(test_pick(2, &["y"])),
                ),
                DialogItem::Row(RowDef::labelled(
                    "B",
                    PrimaryDef::Elem {
                        elem: iced::widget::Space::new().into(),
                        width: 90.0,
                    },
                )
                .peer(PrimaryDef::Elem {
                    elem: iced::widget::Space::new().into(),
                    width: 300.0,
                })),
                DialogItem::Row(
                    RowDef::labelled("C", test_pick(3, &["x"]))
                        .peer(test_pick(4, &["a longer peer entry"])),
                ),
            ],
        )];
        let stacks = compute_stacks(&sections, 14.0);
        assert_eq!(stacks.peer_w, 300.0);
        assert_eq!(stacks.peer_pick_w, pw(&["a longer peer entry"]));
        assert_eq!(stacks.peer_build_width(true, pw(&["y"])), stacks.peer_pick_w);
        assert_eq!(stacks.peer_build_width(false, 300.0), 300.0);
    }

    #[test]
    fn a_peer_label_counts_into_the_peer_stack_not_the_pick_width() {
        let sections = vec![DialogSection::new(
            "S",
            vec![DialogItem::Row(
                RowDef::labelled("A", test_pick(1, &["x"])).peer_with_label(
                    "Peer label",
                    test_pick(2, &["y"]),
                    None,
                ),
            )],
        )];
        let stacks = compute_stacks(&sections, 14.0);
        let gap = Stacks::stack_gap(14.0);
        assert_eq!(
            stacks.peer_w,
            pw(&["y"]) + text_width("Peer label", 14.0) + gap
        );
        assert_eq!(stacks.peer_pick_w, pw(&["y"]));
        assert_eq!(stacks.peer_build_width(true, pw(&["y"])), pw(&["y"]));
    }
}