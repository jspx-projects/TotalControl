//! RME-style startup mismatch dialog.
//!
//! TotalMix FX shows this when the unit's saved mixer state and the host
//! state differ, and offers the same two directions.  The UC exposes only
//! the clock/optical/switch registers and queued front-panel gain/volume
//! changes for comparison; see `docs/UC-PARAMETER-SYNC.md`.

use iced::widget::{button, column, container, opaque, row, scrollable, text, Space};
use iced::{Alignment, Background, Color, Element, Length};

use crate::app::{Message, TotalControl};
use crate::theme;
use crate::widgets::strip::centered_label_auto;
use crate::widgets::strip::centered_label_colored_auto;

const CARD_W: f32 = 760.0;
/// More rows than this would make the dialog taller than the window on a
/// small display, so the list gets a fixed height and its own scrollbar.
const MAX_VISIBLE_MISMATCHES: usize = 6;
const MISMATCH_ROW_H: f32 = 24.0;

fn uses_scroll_list(items: usize) -> bool {
    items > MAX_VISIBLE_MISMATCHES
}

pub fn mismatch_modal(state: &TotalControl) -> Element<'_, Message> {
    let scale = state.ui_scale;
    // Match the Control Room Settings dialog, which uses 16 pt for its
    // labels, sections, pickers and values at the current UI scale.
    let text_size = theme::TEXT_DIALOG * scale;
    let Some(mismatch) = &state.startup_mismatch else {
        return Space::new().into();
    };

    let mut differences = column![].spacing(theme::SPACE_SM * scale);
    for item in &mismatch.items {
        differences = differences.push(
            text(format!("• {item}"))
                .color(theme::text_primary())
                .size(text_size),
        );
    }
    let differences: Element<'_, Message> = if uses_scroll_list(mismatch.items.len()) {
        scrollable(differences)
            .direction(scrollable::Direction::Vertical(theme::thin_scrollbar()))
            .height(Length::Fixed(
                MAX_VISIBLE_MISMATCHES as f32 * MISMATCH_ROW_H * scale,
            ))
            .width(Length::Fill)
            .style(theme::scrollable)
            .into()
    } else {
        differences.into()
    };

    let ucx = state.device.is_ucx_model();
    // Link-mode questions arrive one group at a time (channel/FX, then
    // mixer state), like the reference host's two dialogs. The direct
    // path keeps its combined wording.
    let subtitle = match &mismatch.group_label {
        Some(label) => format!("{label} of device and TotalControl are different."),
        None if ucx => "The device and TotalControl mixer states are different.".to_string(),
        None => {
            "Channel and FX settings of the device and TotalControl are different.".to_string()
        }
    };
    let card = opaque(
        container(
            column![
                text("Mismatch detected")
                    .color(theme::text_primary())
                    .size(text_size),
                text(subtitle)
                .color(theme::text_sec())
                .size(text_size),
                differences,
                text(if ucx {
                    "The UCX state dump covers input and output levels, mute, EQ, \
                     dynamics, FX returns and matrix sends. Choosing Use device settings \
                     adopts those decoded values on the unit and in TotalControl. The \
                     options word and host-only names and trims stay at the TotalControl \
                     scene."
                } else {
                    "The UC stores its matrix, faders and loopback, but only the clock, \
                     optical format, 48 V, PAD and Inst registers can be read back. \
                     Choosing Device -> TotalControl applies the readable values; the matrix, \
                     faders and loopback stay at the TotalControl scene."
                })
                .color(theme::text_sec())
                .size(text_size),
                row![
                    button(centered_label_auto(
                        "Use TotalControl settings (default)",
                        text_size,
                    ))
                    .padding([theme::SPACE_SM * scale, theme::SPACE_LG * scale])
                    .style(theme::segment_button(true))
                    .on_press(Message::MismatchUseTotalcontrol),
                    button(centered_label_auto("Use device settings", text_size))
                        .padding([theme::SPACE_SM * scale, theme::SPACE_LG * scale])
                        .style(theme::ghost_button)
                        .on_press(Message::MismatchUseDevice),
                ]
                .spacing(theme::SPACE_LG * scale)
                .align_y(Alignment::Center),
                row![
                    button(centered_label_colored_auto(
                        "Always use TotalControl settings",
                        text_size,
                        theme::text_sec(),
                    ))
                    .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
                    .style(theme::plain_button)
                    .on_press(Message::MismatchAlwaysTotalcontrol),
                    button(centered_label_colored_auto(
                        "Always use device settings",
                        text_size,
                        theme::text_sec(),
                    ))
                    .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
                    .style(theme::plain_button)
                    .on_press(Message::MismatchAlwaysDevice),
                ]
                .spacing(theme::SPACE_LG * scale)
                .align_y(Alignment::Center),
            ]
            .spacing(theme::SPACE_XL * scale)
            .width(Length::Fill),
        )
        .style(theme::dialog)
        .padding(theme::SPACE_XXL * scale)
        .width(Length::Fill)
        .max_width(CARD_W * scale),
    );

    opaque(
        container(card)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &iced::Theme| container::Style {
                background: Some(Background::Color(Color {
                    a: 0.65,
                    ..Color::BLACK
                })),
                ..container::Style::default()
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_differences_fit_without_a_scroll_list() {
        assert!(!uses_scroll_list(MAX_VISIBLE_MISMATCHES));
    }

    #[test]
    fn seven_differences_use_the_scroll_list() {
        assert!(uses_scroll_list(MAX_VISIBLE_MISMATCHES + 1));
    }
}
