//! The one menu card, used by every menu in the app: the Options
//! menu, the Workspace menu, the EQ hamburger menu and its
//! submenus, the EQ type dropdown and the Control Room Assign
//! menu's two levels. It is
//! configurable enough for those menus without new variants:
//! items carry their own message, hover message, disabled state
//! and optional text colour, the caller picks the text size, the
//! selected item's index and an optional scrolling height, and
//! the width always derives from the widest item.
//!
//! Menu text does not scale with the GUI. Every caller passes the
//! one font setting (`dialog_text_size`) as the text size and its
//! own padding scale derived from that size (`text_size / 14.0`),
//! so a menu's glyphs and padding follow the font setting at
//! every window size. GUI scale only places the card.
//!
//! The construction is the Options menu's, in one place: ghost
//! items with left labels at zero spacing in a dialog card. A card
//! is only as wide as its widest item's text — measured with the
//! rendered font (`dialog::text_width`, the same measuring law the
//! dialog stacks use), an expandable item's `▸` marker measured
//! as part of its label — plus the item and card padding and one
//! small slack (`SPACE_MD`), so a label measured a hair narrow
//! against the rendered font still fits on one line instead of
//! wrapping. Callers place the card; a submenu flies out beside
//! its parent item and never covers the main card.
//!
//! A menu is an overlay, never a layout participant. The one
//! composition is `overlay_layer`: a press catcher over the
//! host's whole area with the cards painted above it. A host
//! stacks that layer over its content and changes no allocation
//! for the menu — opening a menu moves nothing beneath it, in
//! any host. `place_cards` flips the pair inside the host's
//! visible bound; widening an allocation to fit the pair is not
//! a placement mode this widget offers.

use iced::widget::{button, column, container, mouse_area, opaque, row, scrollable};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::theme;

use super::dialog::text_width;

/// One menu item: a label, the message its press sends, and the
/// standard decorations. A disabled item sends nothing. Whether an
/// item is the selected one is not an item property: the caller
/// passes the selected index to `menu_card` once, and the widget
/// renders that item with the selected face (`theme::menu_item_button`,
/// the one hover and selected law every menu shares).
pub struct MenuItem {
    label: String,
    message: Option<Message>,
    hover_message: Option<Message>,
    color: Option<Color>,
    compact: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, message: Message) -> Self {
        Self {
            label: label.into(),
            message: Some(message),
            hover_message: None,
            color: None,
            compact: false,
        }
    }

    /// Render compact: an absolute (1.0x) line height and tight
    /// vertical padding (`compact_item_height`), for long lists
    /// that must fit a bounded panel without scrolling — the EQ
    /// preset slot lists. The glyph size is unchanged.
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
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

    /// Send this message when the pointer enters the item — the
    /// standard hover that opens an expandable item's submenu
    /// (and, on a plain item, closes another item's submenu).
    pub fn on_hover(mut self, message: Message) -> Self {
        self.hover_message = Some(message);
        self
    }
}

/// The card padding at a menu's padding scale: the small standard
/// spacing, in the font setting's units.
pub fn card_padding(scale: f32) -> f32 {
    theme::SPACE_SM * scale
}

/// One item's height at its text size and padding scale: the text
/// line plus its vertical padding. The line height is the dialog
/// law shared with the dialog stacks (`1.3 ×` the text size;
/// `widgets::dialog`'s row law) — menu items render plain text at
/// the default line height, so this is their rendered height. A
/// caller aligning a submenu with its parent item derives the
/// offset, and a caller bounding a scrolling submenu derives its
/// height, from this one law.
pub fn item_height(text_size: f32, scale: f32) -> f32 {
    text_size * 1.3 + 2.0 * theme::SPACE_SM * scale
}

/// One compact item's height: the text line at an absolute (1.0x)
/// line height plus tight vertical padding. A caller fitting a
/// long list into a panel derives the list height from this law
/// (`count * compact_item_height(..)` plus card padding).
pub fn compact_item_height(text_size: f32, scale: f32) -> f32 {
    text_size + 2.0 * theme::SPACE_TIGHT * scale
}

/// A label's measured width, an expandable item's trailing `▸`
/// marker included: the marker is measured as its own glyph run
/// (`" ▸"` after the trimmed label) so the width never depends on
/// whether the measuring font carries the marker at all.
fn measured_width(label: &str, text_size: f32) -> f32 {
    match label.strip_suffix('▸') {
        Some(base) => {
            text_width(base.trim_end(), text_size) + text_width(" ▸", text_size)
        }
        None => text_width(label, text_size),
    }
}

/// Whether the item at `index` carries the selected face: the
/// card's one selected index, and no other item property. A host
/// passes the open submenu's parent index, or the current value's
/// index in a single-level list, or `None` when the list has no
/// current value (an action list, or a list that does not offer
/// the current value again because its face already shows it).
fn is_selected(selected: Option<usize>, index: usize) -> bool {
    selected == Some(index)
}

/// Build the menu card for `items` at `text_size` glyphs with
/// padding at `scale` (the font setting's own scale — see the
/// module doc). `selected` is the index of the item carrying the
/// selected face (see `is_selected`); every other item renders in
/// the resting face and takes the hover face under the pointer.
/// Returns the card element and its outer width (content plus
/// card padding), so a caller placing a submenu beside the card
/// can anchor from it. With `height`, the item list scrolls
/// inside the card at that height (the EQ submenu's panel-height
/// bound).
pub fn menu_card<'a>(
    items: Vec<MenuItem>,
    text_size: f32,
    scale: f32,
    selected: Option<usize>,
    height: Option<f32>,
) -> (Element<'a, Message>, f32) {
    let card_pad = card_padding(scale);
    let widest = items
        .iter()
        .map(|item| measured_width(&item.label, text_size))
        .fold(0.0f32, f32::max);
    // Item padding plus one `SPACE_MD` of slack: an exactly
    // measured label can still wrap against the rendered font.
    let content_w = widest + 3.0 * theme::SPACE_MD * scale;

    let mut col = column![].spacing(0.0).width(Length::Fixed(content_w));
    for (index, item) in items.into_iter().enumerate() {
        // Plain text at the default line height (`1.3 ×` size, the
        // `item_height` law), never wrapping: the measured width
        // above fits it on one line, and a label that still runs
        // long clips instead of growing the item's height.
        let mut label = iced::widget::text(item.label)
            .size(text_size)
            .width(Length::Fill)
            .wrapping(iced::widget::text::Wrapping::None);
        if item.compact {
            label = label.line_height(iced::widget::text::LineHeight::Absolute(
                iced::Pixels(text_size),
            ));
        }
        if let Some(color) = item.color {
            label = label.color(color);
        }
        let vertical_pad = if item.compact {
            theme::SPACE_TIGHT * scale
        } else {
            theme::SPACE_SM * scale
        };
        let btn = button(label)
            .padding([vertical_pad, theme::SPACE_MD * scale])
            .width(Length::Fill);
        // One face law for every item (`theme::menu_item_button`,
        // the Control Room Assign menu's faces): a brighter hover,
        // the selected face on the card's selected index.
        let btn = btn.style(theme::menu_item_button(is_selected(selected, index)));
        let btn = match item.message {
            Some(message) => btn.on_press(message),
            None => btn,
        };
        // Hover rides on a mouse area around the button, the
        // Assign menu's pattern: entering the item sends the
        // hover message while the button keeps its own press.
        let btn: Element<'a, Message> = match item.hover_message {
            Some(message) => mouse_area(btn).on_enter(message).into(),
            None => btn.into(),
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

/// Where a triggering control stands for placement (`place_cards`).
/// The anchor owns both edges a card can align to, and the caller
/// names which kind it is at the call site — it never passes two
/// bare coordinates positioned by convention:
///
/// - [`MenuAnchor::span`]: the normal trigger. The card's left edge
///   aligns with the trigger's left edge and expands right; flipped,
///   its right edge aligns with the trigger's right edge.
/// - [`MenuAnchor::trailing_edge`]: a trigger whose marker sits
///   inside its face (the strip-bottom submix selector's triangle).
///   The card's left edge aligns with that marker's right edge, so
///   the card opens right beside the marker instead of a trigger
///   width away; flipped, its right edge aligns with the trigger's
///   right edge. The widget that paints the marker owns the
///   marker's edge and supplies the anchor (see
///   `strip::submix_menu_anchor`); hosts never recompute it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuAnchor {
    /// Where the main card's left edge stands when it opens right.
    open_left: f32,
    /// Where the main card's right edge stands when the pair flips.
    flip_right: f32,
}

impl MenuAnchor {
    /// The trigger's whole span: open at its left edge, flip to its
    /// right edge.
    pub fn span(left: f32, right: f32) -> Self {
        Self { open_left: left, flip_right: right }
    }

    /// An interior trailing edge: open at `open_left` (the marker's
    /// right edge), flip to the trigger's right edge `flip_right`.
    pub fn trailing_edge(open_left: f32, flip_right: f32) -> Self {
        Self { open_left, flip_right }
    }
}

/// Where a main card and its open submenu stand, from one law for
/// every host: the main card's left edge at its anchor's open edge
/// (`anchor`), expanding right, the submenu beside it on the
/// right; when the pair would pass `right_bound`, the pair flips —
/// the main card right-aligned with the anchor's flip edge, the
/// submenu to its left. Neither card's left edge passes
/// `left_bound`. `right_bound` is the host's visible right edge
/// (the window's, a block's, a panel's): flipping inside it is the
/// only response to overflow. A menu never widens a host's
/// allocation, so there is no unbounded mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPlacement {
    /// Left edge of the main card, in the host's coordinates.
    pub main_left: f32,
    /// Left edge of the submenu card, when one is open.
    pub sub_left: Option<f32>,
    /// Whether the pair flipped to the anchor's left side.
    pub flipped: bool,
}

/// Place a main card (outer width `main_w`) and its open submenu
/// (outer width `sub_w`, when open) beside `anchor`, under the one
/// law above. `gap` stands between the cards.
pub fn place_cards(
    anchor: MenuAnchor,
    main_w: f32,
    sub_w: Option<f32>,
    gap: f32,
    left_bound: f32,
    right_bound: f32,
) -> MenuPlacement {
    let pair_w = main_w + sub_w.map_or(0.0, |w| gap + w);
    let flipped = anchor.open_left + pair_w > right_bound;
    if flipped {
        let main_left = (anchor.flip_right - main_w).max(left_bound);
        let sub_left = sub_w.map(|w| (main_left - gap - w).max(left_bound));
        MenuPlacement {
            main_left,
            sub_left,
            flipped: true,
        }
    } else {
        let main_left = anchor.open_left.max(left_bound);
        let sub_left = sub_w.map(|w| main_left + main_w + gap);
        MenuPlacement {
            main_left,
            sub_left,
            flipped: false,
        }
    }
}

/// A main card with its open submenu beside it, aligned with the
/// parent item (`dy` below the main card's top). The two cards sit
/// in a row, never nested in a `Stack` whose base layer is the main
/// card: `Stack` lays every layer out within the base layer's size,
/// so a submenu offset by the main card's width would be squeezed
/// into the sliver past the main card's right edge and could
/// neither be seen nor reached. Every flyout menu composes through
/// this one helper (GUI-SPEC §1.1).
pub fn with_submenu<'a>(
    main: Element<'a, Message>,
    sub: Option<(Element<'a, Message>, f32)>,
    gap: f32,
) -> Element<'a, Message> {
    match sub {
        None => opaque(main),
        Some((sub, dy)) => row![
            opaque(main),
            container(opaque(sub)).padding(iced::Padding {
                top: dy,
                ..iced::Padding::ZERO
            }),
        ]
        .spacing(gap)
        .into(),
    }
}

/// A main card and its open submenu as one row of cards, in the
/// order `place_cards` settled: the submenu right of the main card,
/// or left of it when the pair flipped. A host painting the cards
/// as one element uses this; a host stacking them as separate
/// layers places each at its `MenuPlacement` left edge instead.
pub fn pair_row<'a>(
    main: Element<'a, Message>,
    sub: Option<(Element<'a, Message>, f32)>,
    gap: f32,
    flipped: bool,
) -> Element<'a, Message> {
    match sub {
        Some((sub, dy)) if flipped => row![
            container(opaque(sub)).padding(iced::Padding {
                top: dy,
                ..iced::Padding::ZERO
            }),
            opaque(main),
        ]
        .spacing(gap)
        .into(),
        sub => with_submenu(main, sub, gap),
    }
}

/// The one overlay composition for a menu pair: a press catcher
/// filling the host's area below, the cards (in `place_cards`
/// order, via `pair_row`) painted above it at `top` and the
/// placement's left edge. A host stacks this layer over its
/// content at the host's own size (`Length::Fill`); the layer
/// occupies no layout space of its own and moves nothing beneath
/// it. Pressing outside the cards sends `on_close`.
pub fn overlay_layer<'a>(
    main: Element<'a, Message>,
    sub: Option<(Element<'a, Message>, f32)>,
    gap: f32,
    placement: MenuPlacement,
    top: f32,
    on_close: Message,
) -> Element<'a, Message> {
    let row_left = placement
        .sub_left
        .filter(|_| placement.flipped)
        .unwrap_or(placement.main_left);
    let row_cards = pair_row(main, sub, gap, placement.flipped);
    let catcher = mouse_area(
        iced::widget::Space::new()
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(on_close);
    let card_layer = container(opaque(row_cards))
        .align_x(iced::Alignment::Start)
        .align_y(iced::Alignment::Start)
        .padding(iced::Padding {
            left: row_left,
            top,
            right: 0.0,
            bottom: 0.0,
        })
        .width(Length::Fill)
        .height(Length::Fill);
    iced::widget::Stack::new()
        .push(catcher)
        .push(card_layer)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_selected_index_is_selected() {
        assert!(is_selected(Some(2), 2));
        assert!(!is_selected(Some(2), 1));
        assert!(!is_selected(Some(2), 3));
        assert!(!is_selected(None, 0));
        // An index past the list selects nothing.
        assert!(!is_selected(Some(9), 0));
    }

    #[test]
    fn card_is_only_as_wide_as_its_widest_item() {
        let items = vec![
            MenuItem::new("Ab", Message::Tick),
            MenuItem::new("Longer Item", Message::Tick),
        ];
        let (_, outer) = menu_card(items, 12.0, 1.0, None, None);
        let expect = text_width("Longer Item", 12.0)
            + 3.0 * theme::SPACE_MD
            + 2.0 * theme::SPACE_SM;
        assert!((outer - expect).abs() < 0.01, "{outer} != {expect}");
    }

    #[test]
    fn compact_items_are_one_line_plus_tight_padding() {
        assert!((compact_item_height(14.0, 1.0) - 18.0).abs() < 0.01);
        assert!(compact_item_height(14.0, 1.0) < item_height(14.0, 1.0));
        // Sixteen preset slots fit a 350px panel from its top at
        // the default text size (the EQ Rename submenu's law).
        let list = 16.0 * compact_item_height(14.0, 1.0) + 2.0 * card_padding(1.0);
        let avail = 350.0 - card_padding(1.0) - 22.0 - theme::FLYOUT_PAD;
        assert!(list < avail, "list {list} >= avail {avail}");
    }

    #[test]
    fn cards_open_right_of_the_anchor_and_flip_at_the_bound() {
        // The pair fits before the bound: the main card at the
        // anchor's left edge, the submenu right of it.
        let p = place_cards(
            MenuAnchor::span(100.0, 124.0),
            90.0,
            Some(120.0),
            2.0,
            0.0,
            400.0,
        );
        assert_eq!(p.main_left, 100.0);
        assert_eq!(p.sub_left, Some(192.0));
        assert!(!p.flipped);
        // The pair passes the bound: the main card right-aligned
        // with the anchor's right edge, the submenu to its left.
        let p = place_cards(
            MenuAnchor::span(300.0, 324.0),
            90.0,
            Some(120.0),
            2.0,
            0.0,
            400.0,
        );
        assert_eq!(p.main_left, 234.0);
        assert_eq!(p.sub_left, Some(112.0));
        assert!(p.flipped);
        // The bound is the host's visible edge: a pair anchored
        // past it flips instead of widening anything (there is no
        // growth mode to widen with).
        // No submenu: the main card alone flips at the bound.
        let p = place_cards(
            MenuAnchor::span(350.0, 374.0),
            90.0,
            None,
            2.0,
            0.0,
            400.0,
        );
        assert_eq!(p.main_left, 284.0);
        assert_eq!(p.sub_left, None);
        assert!(p.flipped);
        // Left edges never pass the left bound.
        let p = place_cards(
            MenuAnchor::span(30.0, 54.0),
            90.0,
            Some(120.0),
            2.0,
            0.0,
            100.0,
        );
        assert_eq!(p.main_left, 0.0);
        assert_eq!(p.sub_left, Some(0.0));
    }

    #[test]
    fn a_trailing_edge_anchor_opens_at_the_marker_and_flips_to_the_trigger() {
        // A trigger spanning 100..200 whose marker ends at 190: the
        // card opens at 190 (beside the marker, not a trigger width
        // away at 100) and, flipped, its right edge aligns with the
        // trigger's right edge at 200.
        let anchor = MenuAnchor::trailing_edge(190.0, 200.0);
        let p = place_cards(anchor, 90.0, None, 2.0, 0.0, 400.0);
        assert_eq!(p.main_left, 190.0);
        assert!(!p.flipped);
        let p = place_cards(anchor, 90.0, None, 2.0, 0.0, 250.0);
        assert_eq!(p.main_left, 110.0);
        assert!(p.flipped);
    }

    #[test]
    fn submenu_marker_counts_toward_the_width() {
        let (_, outer) = menu_card(
            vec![MenuItem::new("Recall ▸", Message::Tick)],
            12.0,
            1.0,
            None,
            None,
        );
        let expect = text_width("Recall", 12.0)
            + text_width(" ▸", 12.0)
            + 3.0 * theme::SPACE_MD
            + 2.0 * theme::SPACE_SM;
        assert!((outer - expect).abs() < 0.01, "{outer} != {expect}");
    }
}
