//! The left window's vertical scrollbar, drawn as an overlay at the
//! window's right edge — to the right of the FX/Control Room block,
//! which right-aligns to it.  Iced's built-in scrollbar draws inside
//! the scrollable viewport, i.e. left of the block reserve, and
//! stops at the Control Room's top; this overlay spans the full
//! height below the top bar instead.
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

/// Thumb geometry `(thumb_y, thumb_h)` inside a track of
/// `track_h`, or `None` when the content fits the viewport.
fn thumb_geometry(
    scroll_y: f32,
    viewport_h: f32,
    content_h: f32,
    track_h: f32,
    scale: f32,
) -> Option<(f32, f32)> {
    if content_h <= viewport_h || viewport_h <= 0.0 || track_h <= 0.0 {
        return None;
    }
    let min_h = (16.0 * scale).min(track_h);
    let thumb_h = (viewport_h / content_h * track_h).max(min_h);
    let max_scroll = content_h - viewport_h;
    let frac = if max_scroll > 0.0 {
        (scroll_y / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((frac * (track_h - thumb_h), thumb_h))
}

/// The overlay vertical scrollbar for the mixer page.
pub struct VScrollbar {
    pub scroll_y: f32,
    pub viewport_h: f32,
    pub content_h: f32,
    pub scale: f32,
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
                        .is_some_and(|t| now.duration_since(t) > Duration::from_millis(400))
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
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let now = Instant::now();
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
        let Some((thumb_y, thumb_h)) = thumb_geometry(
            self.scroll_y,
            self.viewport_h,
            self.content_h,
            bounds.height,
            self.scale,
        ) else {
            return Vec::new();
        };
        let mut frame = Frame::new(renderer, bounds.size());
        let thumb = Path::new(|b| {
            b.rounded_rectangle(
                Point::new(bounds.width - THUMB_W, thumb_y),
                Size::new(THUMB_W, thumb_h),
                (theme::RADIUS_SM * self.scale.min(1.0)).into(),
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
) -> Element<'a, Message> {
    Canvas::new(VScrollbar {
        scroll_y,
        viewport_h,
        content_h,
        scale,
    })
    .width(Length::Fixed(HIT_W))
    .height(Length::Fill)
    .into()
}
