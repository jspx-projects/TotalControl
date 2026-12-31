//! The settings-dialog primitives: section titles, muted help lines,
//! checkboxes and radios that gray out with their section, and the
//! right-aligned footer.  Changes apply as they are made and the dialog
//! stays open until it is closed.
//!
//! Every settings window composes the one template (GUI-SPEC §16.11):
//! the gray header band, the dark backing and thin outline, the section
//! spacing law and the footer at the standard edge distance. No dialog
//! copies a template value locally; the values live in `theme`.

use iced::widget::{button, checkbox, column, container, radio, row, text, Space};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

/// A section heading: uppercase, secondary colour, dialog text size, no
/// rule line (GUI-SPEC §16.11 level 3). The spacing law around it is
/// applied by [`Body`].
pub fn section(label: impl Into<String>, scale: f32) -> Element<'static, Message> {
    text(label.into())
        .color(theme::text_sec())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

/// A subsection heading inside a section (GUI-SPEC §16.11 level 3): the
/// secondary colour, italics, and two points over the dialog text size.
/// The primary (white) colour is reserved for user-editable content and
/// its labels, so a heading never stands in it; the italic face and the
/// larger size carry the level instead.
pub fn subsection(label: impl Into<String>, scale: f32) -> Element<'static, Message> {
    let italic = iced::Font {
        style: iced::font::Style::Italic,
        ..iced::Font::DEFAULT
    };
    text(label.into())
        .font(italic)
        .color(theme::text_sec())
        .size((theme::TEXT_DIALOG + 2.0) * scale)
        .into()
}

pub fn help(label: impl Into<String>, scale: f32) -> Element<'static, Message> {
    text(label.into())
        .color(theme::text_sec())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

pub fn caption(label: impl Into<String>, scale: f32) -> Element<'static, Message> {
    text(label.into())
        .color(theme::text_primary())
        .size(theme::TEXT_DIALOG * scale)
        .into()
}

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

pub fn action_button(
    label: &'static str,
    message: Message,
    scale: f32,
) -> Element<'static, Message> {
    button(text(label).size(theme::TEXT_DIALOG * scale))
        .padding([theme::SPACE_SM * scale, theme::SPACE_LG * scale])
        .style(theme::ghost_button)
        .on_press(message)
        .into()
}

pub fn footer(buttons: Vec<Element<'static, Message>>, scale: f32) -> Element<'static, Message> {
    let mut r = row![iced::widget::Space::new().width(Length::Fill)]
        .spacing(theme::SPACE_MD * scale)
        .align_y(iced::Alignment::Center)
        .width(Length::Fill);
    for b in buttons {
        r = r.push(b);
    }
    r.into()
}

/// The header band of a tray settings window (GUI-SPEC §16.11): the same
/// gray band an in-app menu dialog carries its name in, at the same
/// height, carrying no name here. The OS window title names the dialog;
/// repeating it in the band would show the title twice.
pub fn header_band(scale: f32) -> Element<'static, Message> {
    container(Space::new().height((theme::TEXT_DIALOG + 2.0) * scale))
        .style(theme::menu_header)
        .padding([theme::SPACE_LG * scale, theme::SPACE_XL * scale])
        .width(Length::Fill)
        .into()
}

/// A footer guarded by the standard dialog edge distance: the actions
/// stand `theme::DIALOG_EDGE_PAD` from the right and bottom edges
/// (GUI-SPEC §16.11). For a page that fills its backing to the edges,
/// where no page padding provides the distance.
pub fn guarded_footer(
    buttons: Vec<Element<'static, Message>>,
    scale: f32,
) -> Element<'static, Message> {
    container(footer(buttons, scale))
        .padding(iced::Padding {
            top: 0.0,
            right: theme::DIALOG_EDGE_PAD * scale,
            bottom: theme::DIALOG_EDGE_PAD * scale,
            left: 0.0,
        })
        .width(Length::Fill)
        .into()
}

/// The space above a dialog footer: one dialog-text line height, separate
/// from the row and section spaces (GUI-SPEC §16.11.1).
pub fn footer_space(scale: f32) -> Element<'static, Message> {
    Space::new().height(theme::TEXT_DIALOG * scale).into()
}

/// Measure text at a dialog text size in the rendered (default) font.
/// The settings windows share the GUI's measurement law (GUI-SPEC
/// §16.11.1): listbox widths come from the rendered font, never from a
/// character-count guess.
pub fn text_width(text: &str, text_size: f32) -> f32 {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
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

/// The closed listbox width for a choice list at a dialog text size: the
/// widest entry measured in the rendered font, plus the chrome constant
/// (GUI-SPEC §16.11.1). A listbox never fills the width of its stack.
pub fn pick_width(choices: &[String], text_size: f32) -> f32 {
    let longest = choices
        .iter()
        .map(|choice| text_width(choice, text_size))
        .fold(0.0f32, f32::max);
    longest + theme::dialog_pick_chrome(text_size)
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

/// A settings-dialog column under the §16.11 spacing law. It inserts the
/// exact spaces between items: 1.5 dialog-text line heights above a
/// section heading (never above the first), 0.15 below a heading to the
/// next row label, half a line above a subsection heading (never above
/// the first in a section) and half a line between rows. The column
/// itself carries no spacing; every gap is an explicit space so the law
/// holds regardless of what each item is.
pub struct Body<'a> {
    column: iced::widget::Column<'a, Message>,
    scale: f32,
    size: f32,
    last: Last,
}

impl<'a> Body<'a> {
    pub fn new(scale: f32) -> Self {
        Self {
            column: column![].spacing(0),
            scale,
            size: theme::TEXT_DIALOG * scale,
            last: Last::Empty,
        }
    }

    pub fn width(mut self, width: Length) -> Self {
        self.column = self.column.width(width);
        self
    }

    fn gap(mut self, em: f32) -> Self {
        self.column = self.column.push(Space::new().height(em * self.size));
        self
    }

    /// A section heading. The first heading in the column carries no
    /// space above it; every later heading carries 1.5 line heights.
    pub fn section(mut self, label: impl Into<String>) -> Self {
        if self.last != Last::Empty {
            self = self.gap(theme::DIALOG_SECTION_GAP_EM);
        }
        self.column = self.column.push(section(label, self.scale));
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
        self.last = Last::SectionHeading;
        self
    }

    /// A subsection heading inside a section: half a line above it after
    /// a row, none above the first heading in the section.
    pub fn subsection(mut self, label: impl Into<String>) -> Self {
        match self.last {
            Last::Empty => {}
            Last::SectionHeading => self = self.gap(theme::DIALOG_SECTION_BELOW_EM),
            Last::SubsectionHeading | Last::Row => {
                self = self.gap(theme::DIALOG_SUBSECTION_GAP_EM)
            }
        }
        self.column = self.column.push(subsection(label, self.scale));
        self.last = Last::SubsectionHeading;
        self
    }

    /// A row or help line. After a heading it stands 0.15 line heights
    /// below it; after another row, half a line.
    pub fn push(mut self, element: Element<'a, Message>) -> Self {
        match self.last {
            Last::Empty => {}
            Last::SectionHeading | Last::SubsectionHeading => {
                self = self.gap(theme::DIALOG_SECTION_BELOW_EM)
            }
            Last::Row => self = self.gap(theme::DIALOG_ROW_GAP_EM),
        }
        self.column = self.column.push(element);
        self.last = Last::Row;
        self
    }

    pub fn into_element(self) -> Element<'a, Message> {
        self.column.into()
    }
}
