//! Vector glyphs for the popup header.
//!
//! The popup draws its own icons instead of relying on font glyphs: the
//! bundled Inter face has no gear, hamburger or pushpin, and a text glyph
//! that falls back to a colour-emoji font does not render on every graphics
//! backend.  These shapes render the same at every panel scale.

use iced::widget::canvas::{
    Canvas, Fill, Frame, Geometry, LineCap, Path, Program, Stroke,
};
use iced::{mouse, Color, Element, Point, Rectangle, Renderer, Theme};

/// One header action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// A gear: the settings pages.
    Settings,
    /// A pushpin; `true` when it holds the popup open.
    Pin(bool),
    /// Three rules: the action menu.
    Menu,
}

/// Draw `glyph` in `color` inside a square of `size` logical pixels.
pub fn view<'a, Message: 'a>(
    glyph: Glyph,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    Canvas::new(GlyphCanvas { glyph, color })
        .width(size)
        .height(size)
        .into()
}

struct GlyphCanvas {
    glyph: Glyph,
    color: Color,
}

impl<Message> Program<Message> for GlyphCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height);
        let color = self.color;
        let c = Point::new(s / 2.0, s / 2.0);
        let line = |width: f32| {
            Stroke::default()
                .with_color(color)
                .with_width(width)
                .with_line_cap(LineCap::Round)
        };

        match self.glyph {
            Glyph::Settings => {
                let ring = s * 0.30;
                let tooth_inner = s * 0.33;
                let tooth_outer = s * 0.43;
                frame.stroke(&Path::circle(c, ring), line(s * 0.10));
                for i in 0..8 {
                    let angle = i as f32 * std::f32::consts::TAU / 8.0;
                    let (sin, cos) = angle.sin_cos();
                    let from = Point::new(
                        c.x + cos * tooth_inner,
                        c.y + sin * tooth_inner,
                    );
                    let to = Point::new(
                        c.x + cos * tooth_outer,
                        c.y + sin * tooth_outer,
                    );
                    frame.stroke(&Path::line(from, to), line(s * 0.10));
                }
            }
            Glyph::Pin(pinned) => {
                let head = Path::circle(Point::new(c.x, s * 0.30), s * 0.20);
                let body = Path::new(|b| {
                    b.move_to(Point::new(s * 0.36, s * 0.40));
                    b.line_to(Point::new(s * 0.64, s * 0.40));
                    b.line_to(Point::new(s * 0.56, s * 0.66));
                    b.line_to(Point::new(s * 0.44, s * 0.66));
                    b.close();
                });
                let needle = Path::line(
                    Point::new(c.x, s * 0.64),
                    Point::new(c.x, s * 0.90),
                );
                if pinned {
                    frame.fill(&head, Fill::from(color));
                    frame.fill(&body, Fill::from(color));
                } else {
                    frame.stroke(&head, line(s * 0.08));
                    frame.stroke(&body, line(s * 0.08));
                }
                frame.stroke(&needle, line(s * 0.09));
            }
            Glyph::Menu => {
                for i in 0..3 {
                    let y = s * (0.30 + 0.20 * i as f32);
                    frame.stroke(
                        &Path::line(
                            Point::new(s * 0.20, y),
                            Point::new(s * 0.80, y),
                        ),
                        line(s * 0.09),
                    );
                }
            }
        }

        vec![frame.into_geometry()]
    }
}
