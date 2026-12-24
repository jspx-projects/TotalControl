//! The pause mark on the Mute and Solo masters and their held channels.
//!
//! One reference for every pause face: the master M/S buttons and the
//! per-channel M/S buttons draw the same mark at the same proportion of the
//! letter they accompany. The mark is two short, thick bars rather than a
//! text glyph such as `||`: the text pipes are full cap height and thin,
//! which reads as "or" next to the letter. The bars are a fixed fraction of
//! the label height, so the master and the channel button carry the same
//! proportion at every scale. The master letter is larger only because its
//! button is larger; the ratio is identical.

use iced::widget::{container, row, Space};
use iced::{Color, Element, Length};

/// Mark height as a fraction of the label font size.
const HEIGHT_RATIO: f32 = 0.70;
/// Bar width as a fraction of the mark height.
const BAR_WIDTH_RATIO: f32 = 0.44;
/// Gap between the two bars as a fraction of the mark height.
const BAR_GAP_RATIO: f32 = 0.32;
/// Gap between the mark and the letter as a fraction of the label font size.
pub const LETTER_GAP_RATIO: f32 = 0.40;

/// A pause mark in `color` for a label drawn at `label_size` (the font size,
/// already scaled). The mark is vertically centred on the label's centre.
pub fn pause_mark<'a, Message: 'a>(color: Color, label_size: f32) -> Element<'a, Message> {
    let height = (HEIGHT_RATIO * label_size).max(3.0);
    let width = (BAR_WIDTH_RATIO * height).max(1.5);
    let gap = (BAR_GAP_RATIO * height).max(1.0);
    let bar = move || {
        container(Space::new())
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .style(move |_theme| container::Style {
                background: Some(color.into()),
                ..container::Style::default()
            })
    };
    row![bar(), bar()]
        .spacing(gap)
        .align_y(iced::Alignment::Center)
        .into()
}