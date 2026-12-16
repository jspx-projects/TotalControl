//! The left window's vertical scrollbar, drawn as an overlay at the
//! window's right edge — to the right of the FX/Control Room block,
//! which right-aligns to it.  Iced's built-in scrollbar draws inside
//! the scrollable viewport, i.e. left of the block reserve, and
//! stops at the Control Room's top; this overlay spans the full
//! height below the top bar instead.  The thumb drags like a normal
//! scrollbar thumb (and a track click pages), publishing the target
//! offset for the page scrollable to apply.

use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::{mouse, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::app::Message;
use crate::theme;

/// Drag state: the grab offset inside the thumb, in canvas pixels.
#[derive(Default)]
pub struct State {
    drag: Option<f32>,
}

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
        let pos = cursor.position_over(bounds)?;
        let max_scroll = (self.content_h - self.viewport_h).max(0.0);
        let to_y = |frac: f32| -> f32 { frac.clamp(0.0, 1.0) * max_scroll };
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let thumb = thumb_geometry(
                    self.scroll_y,
                    self.viewport_h,
                    self.content_h,
                    bounds.height,
                    self.scale,
                )?;
                if pos.y >= bounds.y + thumb.0 && pos.y <= bounds.y + thumb.0 + thumb.1 {
                    state.drag = Some(pos.y - bounds.y - thumb.0);
                } else {
                    // Track click: page toward the click.
                    let dir = if pos.y < bounds.y + thumb.0 {
                        -1.0
                    } else {
                        1.0
                    };
                    let target = (self.scroll_y + dir * self.viewport_h * 0.9)
                        .clamp(0.0, max_scroll);
                    return Some(
                        canvas::Action::publish(
                            crate::app::Message::WorkspaceScrollToY(target).into(),
                        )
                        .and_capture(),
                    );
                }
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let grab = state.drag?;
                let thumb_h = thumb_geometry(
                    self.scroll_y,
                    self.viewport_h,
                    self.content_h,
                    bounds.height,
                    self.scale,
                )?
                .1;
                let range = (bounds.height - thumb_h).max(1.0);
                let frac = (pos.y - bounds.y - grab) / range;
                Some(
                    canvas::Action::publish(
                        crate::app::Message::WorkspaceScrollToY(to_y(frac)).into(),
                    )
                    .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &State,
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
                Point::new(0.0, thumb_y),
                Size::new(bounds.width, thumb_h),
                (theme::RADIUS_SM * self.scale.min(1.0)).into(),
            )
        });
        // The same mid-gray the built-in rails rest in.
        frame.fill(
            &thumb,
            theme::blend(theme::border(), theme::FADER, 0.45),
        );
        vec![frame.into_geometry()]
    }
}

/// The overlay scrollbar element: the thin track width at the
/// window's right edge, full height of its container.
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
    .width(Length::Fixed(theme::THIN_SCROLLBAR_WIDTH))
    .height(Length::Fill)
    .into()
}
