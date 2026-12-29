//! The one menu card. The Options menu is its first user; the
//! other menus (the EQ hamburger menu and its submenus, the EQ
//! type dropdown, the Workspace menu) migrate to it one at a time.
//! It is configurable enough for those migrations without new
//! variants: items carry their own message, disabled and active
//! states and optional text colour, the caller picks the text
//! size and an optional scrolling height, and the width always
//! derives from the widest item.
//!
//! The construction is the Options menu's, in one place: ghost
//! items with left labels at zero spacing in a dialog card. A card
//! is only as wide as its widest item's text — measured with the
//! rendered font (`dialog::text_width`, the same measuring law the
//! dialog stacks use) — plus the item and card padding. Callers
//! place the card; a submenu flies out beside its parent item and
//! never covers the main card.

use iced::widget::{button, column, container, scrollable};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::theme;

use super::dialog::text_width;
use super::strip::left_label_wide_styled;

/// One menu item: a label, the message its press sends, and the
/// standard decorations. A disabled item sends nothing.
pub struct MenuItem {
    label: String,
    message: Option<Message>,
    active: bool,
    color: Option<Color>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, message: Message) -> Self {
        Self {
            label: label.into(),
            message: Some(message),
            active: false,
            color: None,
        }
    }

    /// Highlight the item as the open submenu's parent.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Render inert: pressing it sends nothing.
    pub fn disabled(mut self) -> Self {
        self.message = None;
        self
    }

    /// Colour this item's text (for example a band colour in the
    /// EQ type dropdown).
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
}

/// Build the menu card for `items` at `text_size * scale` glyphs.
/// Returns the card element and its outer width (content plus card
/// padding), so a caller placing a submenu beside the card can
/// anchor from it. With `height`, the item list scrolls inside the
/// card at that height (the EQ submenu's panel-height bound).
pub fn menu_card<'a>(
    items: Vec<MenuItem>,
    text_size: f32,
    scale: f32,
    height: Option<f32>,
) -> (Element<'a, Message>, f32) {
    let card_pad = theme::SPACE_SM * scale;
    let widest = items
        .iter()
        .map(|item| text_width(&item.label, text_size))
        .fold(0.0f32, f32::max);
    let content_w = widest + 2.0 * theme::SPACE_MD * scale;

    let mut col = column![].spacing(0.0).width(Length::Fixed(content_w));
    for item in items {
        let btn = button(left_label_wide_styled(item.label, text_size, item.color))
            .padding([theme::SPACE_SM * scale, theme::SPACE_MD * scale])
            .width(Length::Fill);
        let btn = if item.active {
            btn.style(theme::toggle_button(true, theme::ACCENT))
        } else {
            btn.style(theme::ghost_button)
        };
        let btn = match item.message {
            Some(message) => btn.on_press(message),
            None => btn,
        };
        col = col.push(btn);
    }

    let inner: Element<'a, Message> = match height {
        Some(height) => scrollable(col)
            .direction(scrollable::Direction::Vertical(
                theme::hidden_scrollbar(),
            ))
            .style(theme::scrollable)
            .width(Length::Fixed(content_w))
            .height(Length::Fixed(height))
            .into(),
        None => col.into(),
    };
    let card = container(inner)
        .style(theme::dialog)
        .padding(card_pad)
        .into();
    (card, content_w + 2.0 * card_pad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_only_as_wide_as_its_widest_item() {
        let items = vec![
            MenuItem::new("Ab", Message::Tick),
            MenuItem::new("Longer Item", Message::Tick),
        ];
        let (_, outer) = menu_card(items, 12.0, 1.0, None);
        let expect = text_width("Longer Item", 12.0)
            + 2.0 * theme::SPACE_MD
            + 2.0 * theme::SPACE_SM;
        assert!((outer - expect).abs() < 0.01, "{outer} != {expect}");
    }
}
