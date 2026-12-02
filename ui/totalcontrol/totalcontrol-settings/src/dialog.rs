//! The settings-dialog primitives: section titles, muted help lines,
//! checkboxes and radios that gray out with their section, and the
//! right-aligned footer.  Changes apply as they are made and the dialog
//! stays open until it is closed.

use iced::widget::{button, checkbox, radio, row, text};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme;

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
