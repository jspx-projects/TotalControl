//! Amplitude graph for the Dynamics panel.
//!
//! The horizontal axis is input level and the vertical axis is output level,
//! both in dBFS. The curve shows the compressor above its threshold and the
//! expander below its threshold, with the shared CompEx gain applied. It is a
//! parameter preview, like the graph in the RME Dynamics panel.

use iced::advanced::text as advanced_text;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke, Text};
use iced::{mouse, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use totalcontrol_core::Dynamics;

use crate::theme;

// The display axes start at −75 dB, the TotalMix FX plot origin over a
// 75 dB span. The expander threshold reaches −99..−20 dB and stands at
// −60 dB by default, so a −60 dB axis edge would give the green
// expander segment zero width at the default; at −75 the segment below
// the threshold is visible at every in-range setting.
const IN_MIN: f32 = -75.0;
const IN_MAX: f32 = 0.0;
const OUT_MIN: f32 = -75.0;
const OUT_MAX: f32 = 24.0;

struct DynamicsPlot {
    dynamics: Dynamics,
    scale: f32,
}

fn transfer(db: f32, d: &Dynamics) -> f32 {
    let mut y = db;
    if d.comp_ratio > 1.0 && db > d.comp_threshold_db {
        y = d.comp_threshold_db + (db - d.comp_threshold_db) / d.comp_ratio;
    }
    if d.exp_ratio > 1.0 && db < d.exp_threshold_db {
        y = d.exp_threshold_db + (db - d.exp_threshold_db) * d.exp_ratio;
    }
    y + d.gain_db
}

/// The two threshold ordinates on the plot axis, ordered: the
/// expander segment runs from the axis edge to the lower one, the
/// compressor segment from the higher one to the axis edge.
fn segment_bounds(d: &Dynamics) -> (f32, f32) {
    let exp = d.exp_threshold_db.clamp(IN_MIN, IN_MAX);
    let comp = d.comp_threshold_db.clamp(IN_MIN, IN_MAX);
    if exp <= comp {
        (exp, comp)
    } else {
        (comp, exp)
    }
}

fn x_of(db: f32, plot: Rectangle) -> f32 {
    plot.x + (db - IN_MIN) / (IN_MAX - IN_MIN) * plot.width
}

fn y_of(db: f32, plot: Rectangle) -> f32 {
    plot.y + (1.0 - (db - OUT_MIN) / (OUT_MAX - OUT_MIN)) * plot.height
}

impl<Message> canvas::Program<Message> for DynamicsPlot {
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
        let scale = self.scale;
        // The central plot style (`theme::PlotStyle`): the same
        // config the EQ plot takes, so the two graphical areas
        // match by construction.
        let style = theme::plot_style();
        // The central plot style's graph-area law (`theme::PlotStyle`):
        // full width, a top strip over the graph area, no other
        // margins — the same graphical area in both slideouts.
        let plot = Rectangle::new(
            Point::new(0.0, style.top_margin * scale),
            Size::new(
                bounds.width.max(1.0),
                (bounds.height - style.top_margin * scale).max(1.0),
            ),
        );

        // The central plot style, the EQ plot's: the
        // deep background over the whole canvas — the graph area
        // and its top strip alike, so the graphical area is one
        // background in every slideout plot — the border-colour
        // grid at the grid width, and the unity diagonal as the
        // dim reference line under the curve.
        frame.fill_rectangle(Point::new(0.0, 0.0), bounds.size(), style.background);
        let grid = Stroke::default()
            .with_color(style.grid)
            .with_width(style.grid_width * scale);
        for db in [-75.0, -60.0, -40.0, -20.0, 0.0, 20.0, 24.0] {
            if !(OUT_MIN..=OUT_MAX).contains(&db) {
                continue;
            }
            let y = y_of(db, plot);
            frame.stroke(
                &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                grid.clone(),
            );
        }
        for db in [-75.0, -60.0, -40.0, -20.0, 0.0] {
            let x = x_of(db, plot);
            frame.stroke(
                &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
                grid.clone(),
            );
        }

        let unity = Path::line(
            Point::new(x_of(IN_MIN, plot), y_of(IN_MIN, plot)),
            Point::new(x_of(IN_MAX, plot), y_of(IN_MAX, plot)),
        );
        frame.stroke(
            &unity,
            Stroke::default()
                .with_color(style.reference)
                .with_width(style.grid_width * scale),
        );

        // RME colours the graph by section: green below the expander
        // threshold, blue between the two thresholds, red above the
        // compressor threshold.
        let (low, high) = segment_bounds(&self.dynamics);
        // The one section-colour law (`theme::section_color`): the
        // expander segment green, the shared middle blue, the
        // compressor segment red, each dimmed while Dynamics is off.
        let green = theme::dyn_exp_color(self.dynamics.on);
        let blue = theme::section_color(theme::mute_color(), self.dynamics.on);
        let red = theme::dyn_comp_color(self.dynamics.on);
        let width = style.curve_width * scale;

        let mut segment = |from: f32, to: f32, colour: Color| {
            if to - from < 0.01 {
                return;
            }
            // The curve is cut off at the plot's ±boundaries with
            // interpolated crossing points (GUI-SPEC §4.1, §6):
            // out-of-range runs are not drawn, never drawn flat
            // along the boundary. `transfer` is monotonic, so each
            // sampled stretch clips to one in-range interval.
            let steps = 60;
            let mut samples = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let db = from + (to - from) * (i as f32 / steps as f32);
                samples.push((db, transfer(db, &self.dynamics)));
            }
            let stroke_run = |frame: &mut Frame, run: &[Point]| {
                if run.len() < 2 {
                    return;
                }
                let path = Path::new(|p| {
                    p.move_to(run[0]);
                    for point in &run[1..] {
                        p.line_to(*point);
                    }
                });
                frame.stroke(&path, Stroke::default().with_color(colour).with_width(width));
            };
            let mut run: Vec<Point> = Vec::new();
            for pair in samples.windows(2) {
                let (db0, y0) = pair[0];
                let (db1, y1) = pair[1];
                if (y1 - y0).abs() < f32::EPSILON {
                    continue;
                }
                let t_lo = ((OUT_MIN - y0) / (y1 - y0)).clamp(0.0, 1.0);
                let t_hi = ((OUT_MAX - y0) / (y1 - y0)).clamp(0.0, 1.0);
                let (ta, tb) = if t_lo <= t_hi { (t_lo, t_hi) } else { (t_hi, t_lo) };
                let ya = y0 + (y1 - y0) * ta;
                let yb = y0 + (y1 - y0) * tb;
                if ta >= tb || ya < OUT_MIN || yb > OUT_MAX {
                    // No in-range stretch in this pair (ta == tb is
                    // a single boundary touch): close any open run.
                    if !run.is_empty() {
                        stroke_run(&mut frame, &run);
                        run.clear();
                    }
                    continue;
                }
                let at = |t: f32| {
                    Point::new(
                        x_of(db0 + (db1 - db0) * t, plot),
                        y_of(y0 + (y1 - y0) * t, plot),
                    )
                };
                let (pa, pb) = (at(ta), at(tb));
                match run.last() {
                    Some(last) if (*last - pa).x.abs() < 0.01 && (*last - pa).y.abs() < 0.01 => {
                        run.push(pb);
                    }
                    _ => {
                        if !run.is_empty() {
                            stroke_run(&mut frame, &run);
                        }
                        run = vec![pa, pb];
                    }
                }
            }
            if !run.is_empty() {
                stroke_run(&mut frame, &run);
            }
        };

        segment(IN_MIN, low, green);
        segment(low, high, blue);
        segment(high, IN_MAX, red);

        // The central plot style's label treatment
        // at the micro size, inside the graph area): the output
        // readings at the left inside, the input readings at the
        // bottom inside (the edge readings sit centred on the plot
        // edges and are cut off there, so they are not drawn), and
        // the bypass word in the top-right corner while Dynamics
        // is off.
        {
            let mut label = |content: String, position: Point, align_x, align_y| {
                frame.fill_text(Text {
                    content,
                    position,
                    color: style.label_color,
                    size: (style.label_size * scale).into(),
                    align_x,
                    align_y,
                    ..Text::default()
                });
            };
            label(
                "+24".into(),
                Point::new(plot.x + 3.0 * scale, plot.y - 1.0 * scale),
                advanced_text::Alignment::Left,
                iced::alignment::Vertical::Top,
            );
            // The output readings stand at the left inside over
            // their gridlines (GUI-SPEC §6): every labelled
            // output gridline carries its value there. The 0 dB
            // reading yields when the plot is too short for it to
            // clear the +24 reading above it: two readings never
            // overlap.
            for db in [-60.0, -40.0, -20.0, 0.0] {
                if db == 0.0 {
                    let zero_y = y_of(0.0, plot);
                    if zero_y - plot.y <= (2.0 * style.label_size + 2.0) * scale {
                        continue;
                    }
                }
                label(
                    format!("{db:.0}"),
                    Point::new(
                        plot.x + 3.0 * scale,
                        y_of(db, plot) - 2.0 * scale,
                    ),
                    advanced_text::Alignment::Left,
                    iced::alignment::Vertical::Bottom,
                );
            }
            label(
                "-75".into(),
                Point::new(
                    plot.x + 3.0 * scale,
                    plot.y + plot.height - 2.0 * scale,
                ),
                advanced_text::Alignment::Left,
                iced::alignment::Vertical::Bottom,
            );
            for db in [-60.0, -40.0, -20.0] {
                label(
                    format!("{db:.0}"),
                    Point::new(
                        x_of(db, plot),
                        plot.y + plot.height - 2.0 * scale,
                    ),
                    advanced_text::Alignment::Center,
                    iced::alignment::Vertical::Bottom,
                );
            }
            if !self.dynamics.on {
                label(
                    "BYPASS".into(),
                    Point::new(
                        plot.x + plot.width - 3.0 * scale,
                        plot.y + 1.0 * scale,
                    ),
                    advanced_text::Alignment::Right,
                    iced::alignment::Vertical::Top,
                );
            }
        }

        vec![frame.into_geometry()]
    }
}

pub fn dynamics_plot<'a, Message: 'a>(
    dynamics: Dynamics,
    height: f32,
    scale: f32,
) -> Element<'a, Message> {
    Canvas::new(DynamicsPlot { dynamics, scale })
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expander_segment_has_width_at_the_default_threshold() {
        // The default expander threshold (−60 dB) must stand inside
        // the axis, or the green segment below it has zero width.
        let (low, _) = segment_bounds(&Dynamics::default());
        assert!(low > IN_MIN, "green segment vanished at the default: {low}");
    }

    #[test]
    fn compressor_bends_above_threshold() {
        let d = Dynamics {
            comp_threshold_db: -20.0,
            comp_ratio: 2.0,
            exp_ratio: 1.0,
            ..Dynamics::default()
        };
        assert!((transfer(0.0, &d) + 10.0).abs() < 1e-4);
        assert!((transfer(-30.0, &d) + 30.0).abs() < 1e-4);
    }

    #[test]
    fn expander_bends_below_threshold() {
        let d = Dynamics {
            exp_threshold_db: -40.0,
            exp_ratio: 2.0,
            comp_ratio: 1.0,
            ..Dynamics::default()
        };
        assert!((transfer(-50.0, &d) + 60.0).abs() < 1e-4);
        assert!((transfer(-20.0, &d) + 20.0).abs() < 1e-4);
    }

    #[test]
    fn shared_gain_offsets_the_curve() {
        let d = Dynamics {
            gain_db: 3.0,
            comp_ratio: 1.0,
            exp_ratio: 1.0,
            ..Dynamics::default()
        };
        assert!((transfer(-12.0, &d) + 9.0).abs() < 1e-4);
    }
}
