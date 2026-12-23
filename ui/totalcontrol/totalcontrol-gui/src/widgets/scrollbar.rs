//! The left window's scrollbars. The vertical one is an overlay at
//! the window's right edge — to the right of the FX/Control Room
//! block, which right-aligns to it — and spans the full height below
//! the top bar. Its channel is always present as a resting-color
//! track; its thumb shows only while the content is taller than the
//! viewport.
//!
//! The horizontal bars are per-row: every displayed mixer row owns a
//! channel band directly under its strips, as wide as that row's
//! viewport. The band is always present as a resting-color track;
//! its thumb shows only while that row's content is wider than its
//! viewport. Each bar scrolls its own row.
//!
//! Iced's built-in bars cannot serve either place: inside the
//! scrollable viewport the vertical bar stops at the Control
//! Room's top, and a scrollable reserves no room for a hidden bar,
//! so a built-in horizontal bar would paint over the strips' bottom
//! edge. These bars never paint over content.
//!
//! Interaction follows the fader widget's proven pattern: a press
//! captures the pointer, moves drag from the grab offset, and a
//! release lost outside the thin strip is recovered by timeout (see
//! `fader::lost_release`), so a stale drag can never stick and make
//! plain hover scroll.  The thumb brightens on hover and while
//! dragging, like the built-in rails.

use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::{mouse, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use std::time::{Duration, Instant};

use crate::app::Message;
use crate::theme;

/// Wheel lines to logical pixels, matching the built-in
/// scrollable's own wheel speed.
const WHEEL_LINE_PX: f32 = 60.0;
/// A drag with no input for this long, pointer outside the strip,
/// is a lost release (the fader widget's recovery window).
const LOST_RELEASE_MS: u64 = 400;

/// Drag/hover state: the grab offset inside the thumb, when the
/// last drag input arrived, and whether the cursor is over the thumb.
#[derive(Default)]
pub struct State {
    drag: Option<f32>,
    last_move: Option<Instant>,
    hover: bool,
}

/// Width of the drawn thumb (the track the eye sees), matching
/// `theme::THIN_SCROLLBAR_WIDTH`.
const THUMB_W: f32 = theme::THIN_SCROLLBAR_WIDTH;
/// Hitbox width: wider than the thumb so the thumb is grabbable.
const HIT_W: f32 = 16.0;

/// Thumb geometry `(thumb_offset, thumb_size)` along one axis
/// inside a track of `track_len`, or `None` when the content fits
/// the viewport. Shared by both overlay bars. A sub-pixel overflow
/// counts as fitting, the same law as the built-in scrollable's
/// `SCROLL_FIT_EPSILON`.
pub(crate) fn thumb_geometry(
    scroll: f32,
    viewport: f32,
    content: f32,
    track_len: f32,
    scale: f32,
) -> Option<(f32, f32)> {
    // A non-finite metric (a stale or half-reported viewport) draws
    // no thumb rather than a NaN rectangle.
    if ![scroll, viewport, content, track_len, scale]
        .iter()
        .all(|value| value.is_finite())
        || content <= viewport + iced::widget::scrollable::SCROLL_FIT_EPSILON
        || viewport <= 0.0
        || track_len <= 0.0
    {
        return None;
    }
    let min_len = (16.0 * scale.max(0.0)).min(track_len);
    let thumb_len = (viewport / content * track_len)
        .max(min_len)
        .min(track_len);
    let max_scroll = content - viewport;
    let frac = if max_scroll > 0.0 {
        (scroll / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((frac * (track_len - thumb_len), thumb_len))
}

/// The overlay vertical scrollbar for the mixer page.
pub struct VScrollbar {
    pub scroll_y: f32,
    pub viewport_h: f32,
    pub content_h: f32,
    pub scale: f32,
    /// Keyboard modifiers, so Ctrl+wheel keeps its zoom meaning
    /// instead of scrolling here.
    pub modifiers: iced::keyboard::Modifiers,
}

impl<Message> canvas::Program<Message> for VScrollbar
where
    Message: From<crate::app::Message>,
{
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            canvas::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                // Lost-release recovery (the fader widget's pattern):
                // a drag whose release happened outside this thin
                // strip never arrives, so expire it by timeout —
                // otherwise plain hover keeps scrolling forever.
                if state.drag.is_some()
                    && cursor.position_over(bounds).is_none()
                    && state
                        .last_move
                        .is_some_and(|t| now.duration_since(t) > Duration::from_millis(LOST_RELEASE_MS))
                {
                    state.drag = None;
                    state.last_move = None;
                    return Some(canvas::Action::request_redraw_at(*now));
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = cursor.position_over(bounds)?;
                let thumb = thumb_geometry(
                    self.scroll_y,
                    self.viewport_h,
                    self.content_h,
                    bounds.height,
                    self.scale,
                )?;
                if pos.y >= bounds.y + thumb.0 && pos.y <= bounds.y + thumb.0 + thumb.1 {
                    state.drag = Some(pos.y - bounds.y - thumb.0);
                    state.last_move = Some(Instant::now());
                    state.hover = true;
                    return Some(canvas::Action::capture());
                }
                // Track click: page toward the click.
                let dir = if pos.y < bounds.y + thumb.0 {
                    -1.0
                } else {
                    1.0
                };
                let max_scroll = (self.content_h - self.viewport_h).max(0.0);
                let target =
                    (self.scroll_y + dir * self.viewport_h * 0.9).clamp(0.0, max_scroll);
                Some(
                    canvas::Action::publish(
                        crate::app::Message::WorkspaceScrollToY(target).into(),
                    )
                    .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                // The overlay sits outside the page scrollable's
                // bounds, so the built-in wheel handling never sees
                // a wheel over this strip; scroll from here instead,
                // at the built-in scrollable's own speed.
                if cursor.position_over(bounds).is_none() || self.modifiers.control() {
                    return None;
                }
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y * WHEEL_LINE_PX,
                    mouse::ScrollDelta::Pixels { y, .. } => *y,
                };
                if dy == 0.0 || !dy.is_finite() {
                    return None;
                }
                let max_scroll = (self.content_h - self.viewport_h).max(0.0);
                let target = (self.scroll_y - dy).clamp(0.0, max_scroll);
                if state.drag.is_some() {
                    state.last_move = Some(Instant::now());
                }
                Some(
                    canvas::Action::publish(
                        crate::app::Message::WorkspaceScrollToY(target).into(),
                    )
                    .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let now = Instant::now();
                // Lost-release parity with the fader widget: expire a
                // stale drag here too, not only on redraw, so a
                // re-entering pointer can never resurrect it.
                if state.drag.is_some()
                    && cursor.position_over(bounds).is_none()
                    && state
                        .last_move
                        .is_some_and(|t| now.duration_since(t) > Duration::from_millis(LOST_RELEASE_MS))
                {
                    state.drag = None;
                    state.last_move = None;
                }
                if state.drag.is_some() {
                    // Land, not position_over: the drag continues
                    // with the pointer outside the thin strip.
                    let pos = cursor.land().position()?;
                    let thumb_h = thumb_geometry(
                        self.scroll_y,
                        self.viewport_h,
                        self.content_h,
                        bounds.height,
                        self.scale,
                    )?
                    .1;
                    state.last_move = Some(now);
                    let range = (bounds.height - thumb_h).max(1.0);
                    let frac = (pos.y - bounds.y - state.drag.unwrap()) / range;
                    let max_scroll = (self.content_h - self.viewport_h).max(0.0);
                    return Some(
                        canvas::Action::publish(
                            crate::app::Message::WorkspaceScrollToY(
                                frac.clamp(0.0, 1.0) * max_scroll,
                            )
                            .into(),
                        )
                        .and_capture(),
                    );
                }
                let over_thumb = cursor.position_over(bounds).is_some_and(|pos| {
                    thumb_geometry(
                        self.scroll_y,
                        self.viewport_h,
                        self.content_h,
                        bounds.height,
                        self.scale,
                    )
                    .is_some_and(|(ty, th)| {
                        pos.y >= bounds.y + ty && pos.y <= bounds.y + ty + th
                    })
                });
                if over_thumb != state.hover {
                    state.hover = over_thumb;
                    return Some(canvas::Action::request_redraw_at(now));
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                state.last_move = None;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return Vec::new();
        }
        let mut frame = Frame::new(renderer, bounds.size());
        let thumb_w = THUMB_W.min(bounds.width).max(0.0);
        let radius = (theme::RADIUS_SM * self.scale.min(1.0)).into();
        // The always-reserved channel, in the border colour like the
        // horizontal bar's track. It stands at every window size; only
        // the thumb comes and goes with the overflow.
        let track = Path::new(|b| {
            b.rounded_rectangle(
                Point::new((bounds.width - thumb_w).max(0.0), 0.0),
                Size::new(thumb_w, bounds.height),
                radius,
            )
        });
        frame.fill(&track, theme::border());
        // The thumb, only while the content overflows vertically.
        let Some((thumb_y, thumb_h)) = thumb_geometry(
            self.scroll_y,
            self.viewport_h,
            self.content_h,
            bounds.height,
            self.scale,
        ) else {
            return vec![frame.into_geometry()];
        };
        let thumb = Path::new(|b| {
            b.rounded_rectangle(
                Point::new((bounds.width - thumb_w).max(0.0), thumb_y),
                Size::new(thumb_w, thumb_h),
                radius,
            )
        });
        // Bright like the built-in rails on hover/drag, mid-gray at rest.
        let color = if state.hover || state.drag.is_some() {
            theme::FADER
        } else {
            theme::blend(theme::border(), theme::FADER, 0.45)
        };
        frame.fill(&thumb, color);
        vec![frame.into_geometry()]
    }
}

/// The overlay scrollbar element: a grabbable strip at the window's
/// right edge, full height of its container.
pub fn vscrollbar<'a>(
    scroll_y: f32,
    viewport_h: f32,
    content_h: f32,
    scale: f32,
    modifiers: iced::keyboard::Modifiers,
) -> Element<'a, Message> {
    Canvas::new(VScrollbar {
        scroll_y,
        viewport_h,
        content_h,
        scale,
        modifiers,
    })
    .width(Length::Fixed(HIT_W))
    .height(Length::Fill)
    .into()
}

/// Hitbox height of the horizontal bar: the band is exactly the
/// drawn track, so the whole band is grab/wheel room.
const HIT_H: f32 = THUMB_W;

/// The horizontal scrollbar of one mixer row. It draws in the row's
/// always-reserved channel band directly under the strips: the track
/// paints in the border colour at every window size, and the thumb
/// rests in the mid-gray blend — brightening only on hover or drag,
/// like the vertical bar — appearing only while this row's content
/// is wider than its viewport. A thumb shorter than the track is the
/// visible sign that the row scrolls sideways. The band sits below
/// the row scrollable's bounds, so the bar and its track never paint
/// over the strips.
pub struct HScrollbar {
    pub row: crate::app::MixerRow,
    pub scroll_x: f32,
    pub viewport_w: f32,
    pub content_w: f32,
    pub scale: f32,
    pub modifiers: iced::keyboard::Modifiers,
}

impl<Message> canvas::Program<Message> for HScrollbar
where
    Message: From<crate::app::Message>,
{
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        // Local y of the drawn track's top edge.
        let track_top = (bounds.height - THUMB_W).max(0.0);
        let in_track = |pos: Point| pos.y - bounds.y >= track_top;
        match event {
            canvas::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                if state.drag.is_some()
                    && cursor.position_over(bounds).is_none()
                    && state
                        .last_move
                        .is_some_and(|t| now.duration_since(t) > Duration::from_millis(LOST_RELEASE_MS))
                {
                    state.drag = None;
                    state.last_move = None;
                    return Some(canvas::Action::request_redraw_at(*now));
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let pos = cursor.position_over(bounds)?;
                if !in_track(pos) || self.modifiers.control() {
                    return None;
                }
                // A wheel over the horizontal bar scrolls
                // sideways: both axes of the delta drive the
                // horizontal offset (a wheel notch is vertical;
                // a trackpad swipe may be either).
                let (dx, dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => (*x * WHEEL_LINE_PX, *y * WHEEL_LINE_PX),
                    mouse::ScrollDelta::Pixels { x, y } => (*x, *y),
                };
                let sideways = dx + dy;
                if sideways == 0.0 || !sideways.is_finite() {
                    return None;
                }
                if state.drag.is_some() {
                    state.last_move = Some(Instant::now());
                }
                let max_scroll = (self.content_w - self.viewport_w).max(0.0);
                let target = (self.scroll_x - sideways).clamp(0.0, max_scroll);
                Some(
                    canvas::Action::publish(
                        crate::app::Message::RowScrollToX(self.row, target).into(),
                    )
                    .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = cursor.position_over(bounds)?;
                if !in_track(pos) {
                    return None;
                }
                let thumb = thumb_geometry(
                    self.scroll_x,
                    self.viewport_w,
                    self.content_w,
                    bounds.width,
                    self.scale,
                )?;
                if pos.x >= bounds.x + thumb.0 && pos.x <= bounds.x + thumb.0 + thumb.1 {
                    state.drag = Some(pos.x - bounds.x - thumb.0);
                    state.last_move = Some(Instant::now());
                    state.hover = true;
                    return Some(canvas::Action::capture());
                }
                let dir = if pos.x < bounds.x + thumb.0 {
                    -1.0
                } else {
                    1.0
                };
                let max_scroll = (self.content_w - self.viewport_w).max(0.0);
                let target =
                    (self.scroll_x + dir * self.viewport_w * 0.9).clamp(0.0, max_scroll);
                Some(
                    canvas::Action::publish(
                        crate::app::Message::RowScrollToX(self.row, target).into(),
                    )
                    .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let now = Instant::now();
                if state.drag.is_some()
                    && cursor.position_over(bounds).is_none()
                    && state
                        .last_move
                        .is_some_and(|t| now.duration_since(t) > Duration::from_millis(LOST_RELEASE_MS))
                {
                    state.drag = None;
                    state.last_move = None;
                }
                if state.drag.is_some() {
                    let pos = cursor.land().position()?;
                    let thumb_w = thumb_geometry(
                        self.scroll_x,
                        self.viewport_w,
                        self.content_w,
                        bounds.width,
                        self.scale,
                    )?
                    .1;
                    state.last_move = Some(now);
                    let range = (bounds.width - thumb_w).max(1.0);
                    let frac = (pos.x - bounds.x - state.drag.unwrap()) / range;
                    let max_scroll = (self.content_w - self.viewport_w).max(0.0);
                    return Some(
                        canvas::Action::publish(
                            crate::app::Message::RowScrollToX(
                                self.row,
                                frac.clamp(0.0, 1.0) * max_scroll,
                            )
                            .into(),
                        )
                        .and_capture(),
                    );
                }
                let over_thumb = cursor.position_over(bounds).is_some_and(|pos| {
                    in_track(pos)
                        && thumb_geometry(
                            self.scroll_x,
                            self.viewport_w,
                            self.content_w,
                            bounds.width,
                            self.scale,
                        )
                        .is_some_and(|(tx, tw)| {
                            pos.x >= bounds.x + tx && pos.x <= bounds.x + tx + tw
                        })
                });
                if over_thumb != state.hover {
                    state.hover = over_thumb;
                    return Some(canvas::Action::request_redraw_at(now));
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                state.last_move = None;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return Vec::new();
        }
        let mut frame = Frame::new(renderer, bounds.size());
        let track_h = THUMB_W.min(bounds.height);
        let track_y = bounds.height - track_h;
        let radius = (theme::RADIUS_SM * self.scale.min(1.0)).into();
        // The always-reserved track, in the border colour. The
        // thumb rests in the mid-gray blend, like the vertical
        // bar's, and brightens only on hover or drag.
        let track = Path::new(|b| {
            b.rounded_rectangle(
                Point::new(0.0, track_y),
                Size::new(bounds.width, track_h),
                radius,
            )
        });
        frame.fill(&track, theme::border());
        // The thumb, only while the content overflows sideways.
        if let Some((thumb_x, thumb_w)) = thumb_geometry(
            self.scroll_x,
            self.viewport_w,
            self.content_w,
            bounds.width,
            self.scale,
        ) {
            let thumb = Path::new(|b| {
                b.rounded_rectangle(
                    Point::new(thumb_x, track_y),
                    Size::new(thumb_w, track_h),
                    radius,
                )
            });
            let color = if state.hover || state.drag.is_some() {
                theme::FADER
            } else {
                theme::blend(theme::border(), theme::FADER, 0.45)
            };
            frame.fill(&thumb, color);
        }
        vec![frame.into_geometry()]
    }
}

/// A mixer row's horizontal scrollbar element: a band as wide as the
/// row's viewport, its drawn track filling the band.
pub fn hscrollbar<'a>(
    row: crate::app::MixerRow,
    scroll_x: f32,
    viewport_w: f32,
    content_w: f32,
    scale: f32,
    modifiers: iced::keyboard::Modifiers,
) -> Element<'a, Message> {
    Canvas::new(HScrollbar {
        row,
        scroll_x,
        viewport_w,
        content_w,
        scale,
        modifiers,
    })
    .width(Length::Fixed(viewport_w.max(0.0)))
    .height(Length::Fixed(HIT_H))
    .into()
}

#[cfg(test)]
mod tests {
    use super::thumb_geometry;

    #[test]
    fn no_thumb_when_the_content_fits_or_metrics_are_degenerate() {
        assert_eq!(thumb_geometry(0.0, 100.0, 100.0, 100.0, 1.0), None);
        assert_eq!(thumb_geometry(0.0, 100.0, 50.0, 100.0, 1.0), None);
        assert_eq!(thumb_geometry(0.0, 0.0, 100.0, 100.0, 1.0), None);
        assert_eq!(thumb_geometry(0.0, 100.0, 200.0, 0.0, 1.0), None);
        assert_eq!(thumb_geometry(f32::NAN, 100.0, 200.0, 100.0, 1.0), None);
        assert_eq!(
            thumb_geometry(0.0, 100.0, f32::INFINITY, 100.0, 1.0),
            None
        );
    }

    #[test]
    fn a_sub_pixel_overflow_counts_as_fitting() {
        // Layout rounding can leave the content a fraction of a pixel
        // taller than the viewport; that must not light an immovable
        // full-height thumb (the sidebar fit case).
        assert_eq!(thumb_geometry(0.0, 995.4, 995.4004, 995.4, 1.0), None);
        assert_eq!(thumb_geometry(0.0, 100.0, 100.9, 100.0, 1.0), None);
        // A real overflow still draws the thumb.
        assert!(thumb_geometry(0.0, 100.0, 102.0, 100.0, 1.0).is_some());
    }

    #[test]
    fn the_thumb_tracks_the_scroll_fraction() {
        // Half the content visible: the thumb is half the track.
        assert_eq!(
            thumb_geometry(0.0, 100.0, 200.0, 100.0, 1.0),
            Some((0.0, 50.0))
        );
        assert_eq!(
            thumb_geometry(50.0, 100.0, 200.0, 100.0, 1.0),
            Some((25.0, 50.0))
        );
        assert_eq!(
            thumb_geometry(100.0, 100.0, 200.0, 100.0, 1.0),
            Some((50.0, 50.0))
        );
        // Overscroll clamps to the ends.
        assert_eq!(
            thumb_geometry(-40.0, 100.0, 200.0, 100.0, 1.0),
            Some((0.0, 50.0))
        );
        assert_eq!(
            thumb_geometry(9_999.0, 100.0, 200.0, 100.0, 1.0),
            Some((50.0, 50.0))
        );
    }

    #[test]
    fn the_thumb_keeps_a_minimum_grip_and_never_exceeds_the_track() {
        let (y, h) = thumb_geometry(0.0, 10.0, 10_000.0, 80.0, 1.0).expect("thumb");
        assert_eq!(h, 16.0);
        assert_eq!(y, 0.0);
        let (y, h) = thumb_geometry(9_990.0, 10.0, 10_000.0, 80.0, 1.0).expect("thumb");
        assert_eq!(y + h, 80.0);
        // A scale whose minimum grip exceeds a short track clamps to it.
        let (_, h) = thumb_geometry(0.0, 10.0, 1_000.0, 8.0, 3.0).expect("thumb");
        assert_eq!(h, 8.0);
    }
}
