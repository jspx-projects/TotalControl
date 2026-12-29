//! Interactive frequency-response editor for the hardware EQ: the three
//! parametric bands plus the low cut, drawn on a log-frequency axis.
//!
//! The curve draws the standard RBJ biquads at the current sample rate:
//! bell, low-shelf and high-shelf bands through the shelf/bell equations
//! with `alpha = sin(w0) / (2Q)` from each band's own Q, the low-pass
//! band as an RBJ low pass, and the low cut as a Butterworth high-pass
//! of order `slope / 6`. The one approximation left is coefficient
//! rounding: the device runs fixed-point coefficients, so its response
//! can differ from this floating-point curve by a small fraction of a
//! dB near the band edges.
//!
//! Drag a band handle to set its frequency and gain at the same time,
//! scroll over a handle to change its Q, and double-click a handle to
//! reset that band. The low-cut handle at the bottom edge moves the
//! cutoff; its slope stays in the buttons below the plot.

use std::f32::consts::PI;
use std::time::Instant;

use iced::advanced::text as advanced_text;
use iced::keyboard::Modifiers;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text};
use iced::{mouse, Color, Point, Rectangle, Renderer, Size, Theme};
use totalcontrol_core::channel::{EqBand, EqBandType, InputEq};

use super::fader::{DOUBLE_CLICK, SCROLL_IDLE};
use crate::theme;

/// Plot widget height at scale 1 (`eq_plot`'s fixed canvas height,
/// margins included). Solved, not hand-set: the EQ panel is exactly
/// the strip height (`strip::EQ_FLYOUT_H`), and everything else in
/// it is fixed — the header top inset (`strip::EQ_TOP`: the strip
/// title's y shifted up by half the header overflow, so row 1
/// stays centred on the title row) and the bottom guard
/// (`FLYOUT_PAD`), six equal inter-row gaps (`SPACE_SM`; header,
/// plot, type, gain, freq, Q, low cut), the header row
/// (`strip::EQ_HEADER_H` — the nameplate text at its default
/// line height, the height row 1's button faces take so their
/// glyphs centre on the face) and the type row
/// (`strip::EQ_TYPE_ROW_H`), and the four knob rows
/// (`EQ_KNOB_BOX`). The plot takes what remains, so the whole panel
/// fits without scrolling and the bottom guard stays inside the
/// panel.
pub(crate) const PLOT_H: f32 = super::strip::STRIP_H
    - (super::strip::EQ_TOP + theme::FLYOUT_PAD)
    - 6.0 * theme::SPACE_SM
    - super::strip::EQ_HEADER_H
    - super::strip::EQ_TYPE_ROW_H
    - 4.0 * super::strip::EQ_KNOB_BOX;
const MARGIN_LEFT: f32 = 0.0;
const MARGIN_RIGHT: f32 = 0.0;
const MARGIN_TOP: f32 = 6.0;
const MARGIN_BOTTOM: f32 = 14.0;

const DB_MIN: f32 = -24.0;
const DB_MAX: f32 = 24.0;
const F_MIN: f32 = 20.0;
const F_MAX: f32 = 20_000.0;
/// The hardware low cut only covers 20-500 Hz, unlike the three EQ bands.
const LC_MAX: f32 = 500.0;

/// Samples along the curve. Enough for the Q=10 peaks to read as peaks at
/// any window width without rebuilding the path per pixel.
const CURVE_POINTS: usize = 180;

const HANDLE_R: f32 = 6.0;
const HIT_R: f32 = 13.0;
const LOW_CUT_HANDLE_R: f32 = 5.0;

/// Callbacks for direct manipulation in the plot. They carry one message
/// per interaction so a drag updates frequency and gain in a single
/// `update`, instead of two state changes arriving separately.
pub struct EqPlotActions<Message> {
    pub on_band: Box<dyn Fn(usize, u16, f32) -> Message>,
    pub on_band_reset: Box<dyn Fn(usize) -> Message>,
    pub on_band_q: Box<dyn Fn(usize, f32) -> Message>,
    pub on_low_cut: Box<dyn Fn(u16) -> Message>,
}

pub fn eq_plot<'a, Message: 'a>(
    eq: InputEq,
    sample_rate: u32,
    scale: f32,
    modifiers: Modifiers,
    actions: EqPlotActions<Message>,
) -> iced::Element<'a, Message> {
    canvas::Canvas::new(EqPlot {
        eq,
        sample_rate,
        scale,
        modifiers,
        actions,
    })
    .width(iced::Length::Fill)
    .height(iced::Length::Fixed(PLOT_H * scale))
    .into()
}

#[derive(Default)]
pub struct State {
    drag: Option<Drag>,
    last_drag_move: Option<Instant>,
    last_click: Option<(Drag, Instant)>,
    last_band: Option<(u16, f32)>,
    last_low_cut: Option<u16>,
    scroll_q: Option<f32>,
    scroll_band: Option<usize>,
    scroll_low_cut: Option<f32>,
    last_scroll: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Band(usize),
    LowCut,
}

struct EqPlot<Message> {
    eq: InputEq,
    sample_rate: u32,
    scale: f32,
    modifiers: Modifiers,
    actions: EqPlotActions<Message>,
}

impl<Message> EqPlot<Message> {
    fn plot_rect(&self, size: Size) -> Rectangle {
        let scale = self.scale;
        Rectangle::new(
            Point::new(MARGIN_LEFT * scale, MARGIN_TOP * scale),
            Size::new(
                (size.width - (MARGIN_LEFT + MARGIN_RIGHT) * scale).max(1.0),
                (size.height - (MARGIN_TOP + MARGIN_BOTTOM) * scale).max(1.0),
            ),
        )
    }

    fn band_handle(&self, band: &EqBand, plot: Rectangle) -> Point {
        let r = HANDLE_R * self.scale;
        Point::new(
            clamp_handle(
                freq_to_x(band.freq_hz as f32, plot),
                plot.x + r,
                plot.x + plot.width - r,
            ),
            clamp_handle(
                db_to_y(band.gain_db.clamp(DB_MIN, DB_MAX), plot),
                plot.y + r,
                plot.y + plot.height - r,
            ),
        )
    }

    fn low_cut_handle(&self, plot: Rectangle) -> Point {
        let r = LOW_CUT_HANDLE_R * self.scale;
        Point::new(
            clamp_handle(
                freq_to_x(self.eq.low_cut_freq_hz as f32, plot),
                plot.x + r,
                plot.x + plot.width - r,
            ),
            plot.y + plot.height,
        )
    }

    fn hit(&self, plot: Rectangle, pos: Point) -> Option<Drag> {
        let mut best: Option<(f32, Drag)> = None;
        for (i, band) in self.eq.bands.iter().enumerate() {
            if band.band_type == EqBandType::Off {
                continue;
            }
            let point = self.band_handle(band, plot);
            let distance = (point.x - pos.x).hypot(point.y - pos.y);
            if distance <= HIT_R * self.scale
                && best.is_none_or(|(best_distance, _)| distance < best_distance)
            {
                best = Some((distance, Drag::Band(i)));
            }
        }

        let point = self.low_cut_handle(plot);
        let distance = (point.x - pos.x).hypot(point.y - pos.y);
        if distance <= (LOW_CUT_HANDLE_R + 4.0) * self.scale
            && best.is_none_or(|(best_distance, _)| distance < best_distance)
        {
            best = Some((distance, Drag::LowCut));
        }

        best.map(|(_, drag)| drag)
    }
}

impl<Message> canvas::Program<Message> for EqPlot<Message> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let plot = self.plot_rect(bounds.size());

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = local_point(bounds, cursor.position_over(bounds)?);
                let target = self.hit(plot, pos)?;
                let now = Instant::now();
                let is_double = state.last_click.is_some_and(|(last, at)| {
                    last == target && now.duration_since(at) < DOUBLE_CLICK
                });

                if is_double {
                    state.last_click = None;
                    state.drag = None;
                    state.last_band = None;
                    state.last_low_cut = None;
                    let message = match target {
                        Drag::Band(band) => (self.actions.on_band_reset)(band),
                        Drag::LowCut => (self.actions.on_low_cut)(20),
                    };
                    return Some(canvas::Action::publish(message).and_capture());
                }

                state.last_click = Some((target, now));
                state.drag = Some(target);
                state.last_drag_move = Some(now);
                state.last_band = None;
                state.last_low_cut = None;
                state.scroll_q = None;
                state.scroll_band = None;
                state.scroll_low_cut = None;
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let target = state.drag?;
                if crate::widgets::fader::lost_release(
                    true,
                    state.last_drag_move,
                    Instant::now(),
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.drag = None;
                    state.last_band = None;
                    state.last_low_cut = None;
                    state.last_drag_move = None;
                    return None;
                }
                state.last_drag_move = Some(Instant::now());
                let pos = local_point(bounds, cursor.land().position()?);
                match target {
                    Drag::Band(band) => {
                        let (freq, gain) = band_at(plot, pos);
                        if state.last_band == Some((freq, gain)) {
                            return None;
                        }
                        state.last_band = Some((freq, gain));
                        Some(
                            canvas::Action::publish((self.actions.on_band)(band, freq, gain))
                                .and_capture(),
                        )
                    }
                    Drag::LowCut => {
                        let freq = low_cut_at(plot, pos);
                        if state.last_low_cut == Some(freq) {
                            return None;
                        }
                        state.last_low_cut = Some(freq);
                        Some(canvas::Action::publish((self.actions.on_low_cut)(freq)).and_capture())
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.drag.take().is_none() {
                    return None;
                }
                state.last_band = None;
                state.last_low_cut = None;
                state.last_drag_move = None;
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorLeft) => {
                if crate::widgets::fader::lost_release(
                    state.drag.is_some(),
                    state.last_drag_move,
                    Instant::now(),
                    false,
                ) {
                    state.drag = None;
                    state.last_band = None;
                    state.last_low_cut = None;
                    state.last_drag_move = None;
                }
                None
            }
            canvas::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                if crate::widgets::fader::lost_release(
                    state.drag.is_some(),
                    state.last_drag_move,
                    *now,
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.drag = None;
                    state.last_band = None;
                    state.last_low_cut = None;
                    state.last_drag_move = None;
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let pos = local_point(bounds, cursor.position_over(bounds)?);
                if self.modifiers.control() {
                    return None;
                }
                let (dy, base_step) = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => (*y, 0.12),
                    mouse::ScrollDelta::Pixels { y, .. } => (*y, 0.02),
                };
                if dy == 0.0 {
                    return None;
                }
                let mult = if self.modifiers.shift() { 0.25 } else { 1.0 };
                let now = Instant::now();
                match self.hit(plot, pos) {
                    Some(Drag::Band(band)) => {
                        let fresh_gesture = state
                            .last_scroll
                            .is_none_or(|last| now.duration_since(last) > SCROLL_IDLE)
                            || state.scroll_band != Some(band);
                        let base = if fresh_gesture {
                            self.eq.bands[band].q
                        } else {
                            state.scroll_q.unwrap_or(self.eq.bands[band].q)
                        };
                        let q = (base * 2f32.powf(dy * base_step * mult)).clamp(0.7, 5.0);
                        state.scroll_q = Some(q);
                        state.scroll_band = Some(band);
                        state.scroll_low_cut = None;
                        state.last_scroll = Some(now);
                        if (q - self.eq.bands[band].q).abs() < 0.001 {
                            return None;
                        }
                        Some(
                            canvas::Action::publish((self.actions.on_band_q)(band, q))
                                .and_capture(),
                        )
                    }
                    Some(Drag::LowCut) => {
                        let fresh_gesture = state
                            .last_scroll
                            .is_none_or(|last| now.duration_since(last) > SCROLL_IDLE)
                            || state.scroll_low_cut.is_none()
                            || state.scroll_band.is_some();
                        let base = if fresh_gesture {
                            self.eq.low_cut_freq_hz as f32
                        } else {
                            state
                                .scroll_low_cut
                                .unwrap_or(self.eq.low_cut_freq_hz as f32)
                        };
                        let freq = (base * 2f32.powf(dy * base_step * mult)).clamp(F_MIN, F_MAX);
                        state.scroll_low_cut = Some(freq);
                        state.scroll_band = None;
                        state.last_scroll = Some(now);
                        let freq = freq.round() as u16;
                        if freq == self.eq.low_cut_freq_hz {
                            return None;
                        }
                        Some(
                            canvas::Action::publish((self.actions.on_low_cut)(freq))
                                .and_capture(),
                        )
                    }
                    None => None,
                }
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
        let mut frame = Frame::new(renderer, bounds.size());
        let scale = self.scale;
        let plot = self.plot_rect(bounds.size());

        frame.fill_rectangle(
            Point::new(plot.x, plot.y),
            Size::new(plot.width, plot.height),
            theme::bg_deep(),
        );

        let grid = Stroke::default()
            .with_color(theme::border())
            .with_width(scale);
        for db in [-24.0, -12.0, 0.0, 12.0, 24.0] {
            let y = db_to_y(db, plot);
            let zero = db == 0.0;
            frame.stroke(
                &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                if zero {
                    Stroke::default()
                        .with_color(theme::ACCENT_DIM)
                        .with_width(scale)
                } else {
                    grid.clone()
                },
            );
        }
        for f in [
            20.0, 50.0, 100.0, 200.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0, 20_000.0,
        ] {
            let x = freq_to_x(f, plot);
            frame.stroke(
                &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
                grid.clone(),
            );
        }

        let rate = if self.sample_rate == 0 {
            48_000.0
        } else {
            self.sample_rate as f32
        };

        // Individual band shapes first, dimmed, so it is obvious which
        // handle is responsible for which part of the combined curve.
        for (i, band) in self.eq.bands.iter().enumerate() {
            if band.band_type == EqBandType::Off {
                continue;
            }
            let points = response_points(plot, |f| band_db(band, f, rate));
            frame.stroke(
                &path_from(&points),
                Stroke::default()
                    .with_color(Color {
                        a: 0.28,
                        ..self.handle_color(state, i)
                    })
                    .with_width(scale),
            );
        }

        draw_low_cut(&mut frame, &self.eq, plot, scale, state.drag);

        // Each band's frequency reads on the graph itself: a thin
        // dotted vertical at its centre frequency — thinner than
        // the low cut's dashed line — starting under the band's
        // number at the plot top, in the larger strip-button size.
        // The number at the top is the one marker: the drag
        // handles carry none. Drawn for every band, Off included: an
        // Off band's frequency still divides the response segments
        // and is edited by its knob. Colours follow the one muting
        // law (`eq_band_color`), dimmed further for an Off band.
        for (i, band) in self.eq.bands.iter().enumerate() {
            let x = clamp_handle(
                freq_to_x(band.freq_hz as f32, plot),
                plot.x + HANDLE_R * scale,
                plot.x + plot.width - HANDLE_R * scale,
            );
            let mut color = theme::eq_band_color(i, self.eq.enabled);
            if band.band_type == EqBandType::Off {
                color = theme::muted(color);
            }
            let dash = 2.0 * scale;
            let gap = 2.5 * scale;
            // The dotted line stops under the band number: it
            // starts below the number's glyph box (its top offset
            // plus its size, plus a small gap).
            let mut y = plot.y + (3.0 + theme::TEXT_STRIP_BUTTON) * scale;
            while y < plot.y + plot.height {
                let end = (y + dash).min(plot.y + plot.height);
                frame.stroke(
                    &Path::line(Point::new(x, y), Point::new(x, end)),
                    Stroke::default().with_color(color).with_width(0.6 * scale),
                );
                y += dash + gap;
            }
            frame.fill_text(Text {
                content: (i + 1).to_string(),
                position: Point::new(x, plot.y + 2.0 * scale),
                color,
                size: (theme::TEXT_STRIP_BUTTON * scale).into(),
                align_x: advanced_text::Alignment::Center,
                align_y: iced::alignment::Vertical::Top,
                ..Text::default()
            });
        }

        // RME TotalMix colours the response line red/green/blue at the
        // logarithmic midpoint between adjacent band centre frequencies.
        // The split is independent of the curve's shape: f1=77 Hz,
        // f2=3 kHz, f3=10 kHz render boundaries at ~481 Hz and ~5.5 kHz,
        // matching the manual's own EQ screenshot. The low cut carries
        // a segment of its own: the part of the curve below its cutoff
        // frequency is orange (`PHANTOM`, muted while the low cut is
        // off), independent of the EQ bypass, like its dashed line.
        let (low_mid, mid_high) = eq_band_boundaries(&self.eq);
        let edges = [F_MIN, low_mid, mid_high, F_MAX];
        let lc_hz = (self.eq.low_cut_freq_hz as f32).clamp(F_MIN, F_MAX);
        let lc_color = if self.eq.low_cut_enabled {
            theme::PHANTOM
        } else {
            theme::muted(theme::PHANTOM)
        };
        for i in 0..3 {
            let (seg_start, seg_end) = (edges[i].max(F_MIN), edges[i + 1].min(F_MAX));
            if seg_end <= seg_start {
                continue;
            }
            let band_color = theme::eq_band_color(i, self.eq.enabled);
            let parts: [(f32, f32, Color); 2] = if lc_hz > seg_start && lc_hz < seg_end {
                [(seg_start, lc_hz, lc_color), (lc_hz, seg_end, band_color)]
            } else if seg_end <= lc_hz {
                [(seg_start, seg_end, lc_color), (seg_start, seg_start, band_color)]
            } else {
                [(seg_start, seg_end, band_color), (seg_start, seg_start, band_color)]
            };
            for (start, end, color) in parts {
                if end <= start {
                    continue;
                }
                let points = response_points_range(plot, start, end, |f| {
                    response_db(&self.eq, f, rate)
                });
                frame.stroke(
                    &path_from(&points),
                    Stroke::default().with_color(color).with_width(1.6 * scale),
                );
            }
        }

        for (i, band) in self.eq.bands.iter().enumerate() {
            if band.band_type == EqBandType::Off {
                continue;
            }
            let point = self.band_handle(band, plot);
            let active = state.drag == Some(Drag::Band(i));
            let handle_color = self.handle_color(state, i);
            let radius = if active {
                (HANDLE_R + 1.0) * scale
            } else {
                HANDLE_R * scale
            };
            // No fill: the response line stays visible through the
            // handle circle, so the curve under the grabbed band reads
            // while dragging. The handle carries no number either:
            // the band numbers stand at the plot top.
            frame.stroke(
                &Path::circle(point, radius),
                Stroke::default()
                    .with_color(handle_color)
                    .with_width(if active { 1.8 } else { 1.3 } * scale),
            );
            if active {
                frame.stroke(
                    &Path::circle(point, radius + 2.0 * scale),
                    Stroke::default()
                        .with_color(theme::ACCENT)
                        .with_width(scale),
                );
            }
        }

        // The labels borrow the frame mutably; scope them so the frame is
        // free again for `into_geometry` below.
        {
            let mut label = |content: String, position: Point, align_x, align_y| {
                frame.fill_text(Text {
                    content,
                    position,
                    color: theme::text_sec(),
                    size: (theme::TEXT_MICRO * scale).into(),
                    align_x,
                    align_y,
                    ..Text::default()
                });
            };
            // The vertical scale sits inside the plot's left border:
            // the plot spans the full panel width, so there is no
            // margin outside it for the labels.
            label(
                "+24".into(),
                Point::new(plot.x + 3.0 * scale, plot.y),
                advanced_text::Alignment::Left,
                iced::alignment::Vertical::Top,
            );
            label(
                "0".into(),
                Point::new(plot.x + 3.0 * scale, db_to_y(0.0, plot)),
                advanced_text::Alignment::Left,
                iced::alignment::Vertical::Center,
            );
            label(
                "-24".into(),
                Point::new(plot.x + 3.0 * scale, plot.y + plot.height),
                advanced_text::Alignment::Left,
                iced::alignment::Vertical::Bottom,
            );
            // Only the interior readings: the 20 Hz and 20 kHz
            // labels sit centred on the plot edges and are cut
            // off there, so they are not drawn.
            for f in [100.0, 1_000.0, 10_000.0] {
                label(
                    freq_label(f).into(),
                    Point::new(freq_to_x(f, plot), plot.y + plot.height + 2.0 * scale),
                    advanced_text::Alignment::Center,
                    iced::alignment::Vertical::Top,
                );
            }
            if !self.eq.enabled {
                label(
                    "BYPASS".into(),
                    Point::new(
                        plot.x + plot.width - 2.0 * scale,
                        plot.y + plot.height - 2.0 * scale,
                    ),
                    advanced_text::Alignment::Right,
                    iced::alignment::Vertical::Bottom,
                );
            }
            if let Some(target) = state.drag {
                let (content, x, color) = match target {
                    Drag::Band(band) => {
                        let b = self.eq.bands[band];
                        (
                            format!(
                                "{}  {}  {:+.1} dB  Q {:.2}",
                                band + 1,
                                freq_label(b.freq_hz as f32),
                                b.gain_db,
                                b.q
                            ),
                            plot.x + plot.width - 4.0 * scale,
                            self.handle_color(state, band),
                        )
                    }
                    Drag::LowCut => (
                        format!("LC  {}", freq_label(self.eq.low_cut_freq_hz as f32)),
                        plot.x + plot.width - 4.0 * scale,
                        theme::ACCENT,
                    ),
                };
                frame.fill_text(Text {
                    content,
                    position: Point::new(x, plot.y + 3.0 * scale),
                    color,
                    size: (theme::TEXT_MICRO * scale).into(),
                    align_x: advanced_text::Alignment::Right,
                    align_y: iced::alignment::Vertical::Top,
                    ..Text::default()
                });
            }
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        match cursor.position_over(bounds) {
            Some(pos) => match self.hit(self.plot_rect(bounds.size()), local_point(bounds, pos)) {
                Some(Drag::LowCut) => mouse::Interaction::ResizingHorizontally,
                Some(Drag::Band(_)) => mouse::Interaction::Grab,
                None => mouse::Interaction::None,
            },
            None => mouse::Interaction::None,
        }
    }
}

impl<Message> EqPlot<Message> {
    fn handle_color(&self, _state: &State, band: usize) -> Color {
        // The one muting law (`theme::eq_band_color`): handles dim
        // with the rest of the display while bypassed. The low cut
        // keeps its own colour: it is independent of the EQ bypass.
        theme::eq_band_color(band, self.eq.enabled)
    }
}

fn clamp_handle(v: f32, lo: f32, hi: f32) -> f32 {
    // During the flyout's open/close animation the plot can briefly be
    // narrower than two handle radii.  f32::clamp panics when lo > hi, so
    // collapse to the midpoint instead of taking the app down.
    if lo <= hi {
        v.clamp(lo, hi)
    } else {
        0.5 * (lo + hi)
    }
}

fn band_at(plot: Rectangle, pos: Point) -> (u16, f32) {
    let t = ((pos.x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
    let freq = F_MIN * (F_MAX / F_MIN).powf(t);
    let db = DB_MAX - ((pos.y - plot.y) / plot.height.max(1.0)).clamp(0.0, 1.0) * (DB_MAX - DB_MIN);
    let db = (db * 10.0).round() / 10.0;
    let db = if db.abs() < 0.15 { 0.0 } else { db };
    (
        freq.round().clamp(F_MIN, F_MAX) as u16,
        // The device register range is +-20 dB; the plot axis runs
        // wider for readability, but handles clamp to the device.
        db.clamp(-20.0, 20.0),
    )
}

fn low_cut_at(plot: Rectangle, pos: Point) -> u16 {
    let t = ((pos.x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
    (F_MIN * (F_MAX / F_MIN).powf(t))
        .round()
        .clamp(F_MIN, LC_MAX) as u16
}

fn response_points(plot: Rectangle, db_at: impl Fn(f32) -> f32) -> Vec<Vec<Point>> {
    let samples: Vec<(Point, f32)> = (0..=CURVE_POINTS)
        .map(|i| {
            let t = i as f32 / CURVE_POINTS as f32;
            let f = F_MIN * (F_MAX / F_MIN).powf(t);
            let db = db_at(f);
            (Point::new(plot.x + plot.width * t, db_to_y(db, plot)), db)
        })
        .collect();
    clipped_segments(plot, &samples)
}

/// Clip a sampled `(point, dB)` curve to the plot's dB range,
/// returning the visible segments. A curve that crosses a
/// boundary is cut off there: each segment ends or starts at the
/// interpolated crossing point on the boundary, and nothing is
/// drawn outside. Clamping instead would paint the out-of-range
/// part flat along the edge — a false shape.
fn clipped_segments(plot: Rectangle, samples: &[(Point, f32)]) -> Vec<Vec<Point>> {
    fn crossing(plot: Rectangle, a: (Point, f32), b: (Point, f32), bound: f32) -> Point {
        let t = ((bound - a.1) / (b.1 - a.1)).clamp(0.0, 1.0);
        Point::new(a.0.x + (b.0.x - a.0.x) * t, db_to_y(bound, plot))
    }
    let inside = |db: f32| (DB_MIN..=DB_MAX).contains(&db);
    let exit_bound = |db: f32| if db > DB_MAX { DB_MAX } else { DB_MIN };
    let mut segments: Vec<Vec<Point>> = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    for pair in samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        match (inside(a.1), inside(b.1)) {
            (true, true) => {
                if current.is_empty() {
                    current.push(a.0);
                }
                current.push(b.0);
            }
            (true, false) => {
                if current.is_empty() {
                    current.push(a.0);
                }
                current.push(crossing(plot, a, b, exit_bound(b.1)));
                segments.push(std::mem::take(&mut current));
            }
            (false, true) => {
                current.push(crossing(plot, a, b, exit_bound(a.1)));
                current.push(b.0);
            }
            (false, false) => {
                // One steep step can cross the whole range between
                // two samples; that crossing piece stays visible.
                let crosses_through =
                    (a.1 < DB_MIN && b.1 > DB_MAX) || (a.1 > DB_MAX && b.1 < DB_MIN);
                if crosses_through {
                    segments.push(vec![
                        crossing(plot, a, b, exit_bound(a.1)),
                        crossing(plot, a, b, exit_bound(b.1)),
                    ]);
                }
            }
        }
    }
    if current.len() >= 2 {
        segments.push(current);
    }
    // A sample landing exactly on a boundary can duplicate its
    // crossing point; zero-length steps draw nothing, so drop
    // consecutive duplicates.
    for segment in &mut segments {
        segment.dedup();
    }
    segments.retain(|segment| segment.len() >= 2);
    segments
}

/// The two colour boundaries on TotalMix's EQ line: the geometric mean
/// (log midpoint) of adjacent band centre frequencies.  TotalMix keeps
/// all three band frequencies present even while a band is Off, and the
/// screenshot in the UCX manual (77 Hz / 3 kHz / 10 kHz) puts the splits
/// at ~481 Hz and ~5.5 kHz.  Frequencies are sorted so the red segment is
/// always the low end, green the middle, blue the high end even if the
/// user enters them out of order.
fn eq_band_boundaries(eq: &InputEq) -> (f32, f32) {
    let mut f = [
        eq.bands[0].freq_hz as f32,
        eq.bands[1].freq_hz as f32,
        eq.bands[2].freq_hz as f32,
    ];
    f.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let low_mid = (f[0].max(1.0) * f[1].max(1.0)).sqrt().clamp(F_MIN, F_MAX);
    let mid_high = (f[1].max(1.0) * f[2].max(1.0)).sqrt().clamp(F_MIN, F_MAX);
    (low_mid.min(mid_high), mid_high)
}

fn response_points_range(
    plot: Rectangle,
    f_start: f32,
    f_end: f32,
    db_at: impl Fn(f32) -> f32,
) -> Vec<Vec<Point>> {
    let start = f_start.max(F_MIN);
    let end = f_end.min(F_MAX).max(start);
    let span = (end / start).max(1.0);
    let t0 = (start / F_MIN).ln() / (F_MAX / F_MIN).ln();
    let t1 = (end / F_MIN).ln() / (F_MAX / F_MIN).ln();
    let steps = ((t1 - t0) * CURVE_POINTS as f32).ceil().clamp(8.0, 120.0) as usize;
    let samples: Vec<(Point, f32)> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let f = start * span.powf(t);
            let db = db_at(f);
            let x = freq_to_x(f, plot);
            (Point::new(x, db_to_y(db, plot)), db)
        })
        .collect();
    clipped_segments(plot, &samples)
}

fn path_from(segments: &[Vec<Point>]) -> Path {
    Path::new(|p| {
        for segment in segments {
            if let Some(first) = segment.first() {
                p.move_to(*first);
            }
            for point in segment.iter().skip(1) {
                p.line_to(*point);
            }
        }
    })
}

fn draw_low_cut(frame: &mut Frame, eq: &InputEq, plot: Rectangle, scale: f32, _drag: Option<Drag>) {
    let x = clamp_handle(
        freq_to_x(eq.low_cut_freq_hz as f32, plot),
        plot.x + LOW_CUT_HANDLE_R * scale,
        plot.x + plot.width - LOW_CUT_HANDLE_R * scale,
    );
    // The low cut's own colour is the standard orange (PHANTOM),
    // as on its button and knob: full while enabled, muted while
    // off, independent of the EQ bypass.
    let color = if eq.low_cut_enabled {
        theme::PHANTOM
    } else {
        theme::muted(theme::PHANTOM)
    };
    let dash = 3.0 * scale;
    let gap = 2.0 * scale;
    let mut y = plot.y;
    while y < plot.y + plot.height {
        let end = (y + dash).min(plot.y + plot.height);
        frame.stroke(
            &Path::line(Point::new(x, y), Point::new(x, end)),
            Stroke::default().with_color(color).with_width(scale),
        );
        y += dash + gap;
    }

    // No marker at the foot of the line: the dashed line alone
    // shows the cutoff, and its hit area stays at the plot's
    // bottom edge where the line ends.
}

fn db_to_y(db: f32, plot: Rectangle) -> f32 {
    plot.y + plot.height * (DB_MAX - db) / (DB_MAX - DB_MIN)
}

fn local_point(bounds: Rectangle, pos: Point) -> Point {
    Point::new(pos.x - bounds.x, pos.y - bounds.y)
}

fn freq_to_x(f: f32, plot: Rectangle) -> f32 {
    let t = (f / F_MIN).log10() / (F_MAX / F_MIN).log10();
    plot.x + plot.width * t
}

fn freq_label(f: f32) -> String {
    if f >= 1_000.0 {
        format!("{}k", f / 1_000.0)
    } else {
        format!("{f:.0}")
    }
}

/// Combined response in dB at `f`, summing the enabled bands and the low
/// cut. Bands are independent biquads, so their magnitudes multiply and
/// their dB values add.
fn response_db(eq: &InputEq, f: f32, rate: f32) -> f32 {
    let bands = eq
        .bands
        .iter()
        .map(|band| band_db(band, f, rate))
        .sum::<f32>();
    bands + low_cut_db(eq, f)
}

fn band_db(band: &EqBand, f: f32, rate: f32) -> f32 {
    if band.band_type == EqBandType::Off {
        return 0.0;
    }
    let (b, a) = band_coeffs(band, rate);
    let w = 2.0 * PI * f / rate;
    let (num_re, num_im) = biquad_response(&b, w);
    let (den_re, den_im) = biquad_response(&a, w);
    let num = (num_re * num_re + num_im * num_im).sqrt();
    let den = (den_re * den_re + den_im * den_im).sqrt();
    20.0 * (num / den).max(1e-9).log10()
}

fn band_coeffs(band: &EqBand, rate: f32) -> ([f32; 3], [f32; 3]) {
    let freq = (band.freq_hz as f32).clamp(10.0, rate * 0.49);
    let q = band.q.max(0.01);
    let gain = band.gain_db;
    let a = 10f32.powf(gain / 40.0);
    let w0 = 2.0 * PI * freq / rate;
    let cos = w0.cos();
    let sin = w0.sin();
    let alpha = sin / (2.0 * q);

    match band.band_type {
        EqBandType::Off => ([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        EqBandType::Bell => (
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        ),
        EqBandType::LowShelf => {
            let sqrt_a = a.sqrt();
            (
                [
                    a * ((a + 1.0) - (a - 1.0) * cos + 2.0 * sqrt_a * alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - 2.0 * sqrt_a * alpha),
                ],
                [
                    (a + 1.0) + (a - 1.0) * cos + 2.0 * sqrt_a * alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - 2.0 * sqrt_a * alpha,
                ],
            )
        }
        EqBandType::HighShelf => {
            let sqrt_a = a.sqrt();
            (
                [
                    a * ((a + 1.0) + (a - 1.0) * cos + 2.0 * sqrt_a * alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - 2.0 * sqrt_a * alpha),
                ],
                [
                    (a + 1.0) - (a - 1.0) * cos + 2.0 * sqrt_a * alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - 2.0 * sqrt_a * alpha,
                ],
            )
        }
        // Band 3's Hi Cut: a second-order low pass, gain ignored.
        EqBandType::LowPass => (
            [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        ),
    }
}

/// Real and imaginary parts of the numerator/denominator at `w`.
fn biquad_response(c: &[f32; 3], w: f32) -> (f32, f32) {
    let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
    let im = -(c[1] * w.sin() + c[2] * (2.0 * w).sin());
    (re, im)
}

/// Butterworth high-pass of order `slope / 6`, normalized to 0 dB well
/// above the cutoff and -3 dB at it.
fn low_cut_db(eq: &InputEq, f: f32) -> f32 {
    if !eq.low_cut_enabled {
        return 0.0;
    }
    let order = (eq.low_cut_slope_db_oct.max(6) / 6) as i32;
    let r = f / eq.low_cut_freq_hz.max(1) as f32;
    let mag = r.powi(order) / (1.0 + r.powi(2 * order)).sqrt();
    20.0 * mag.max(1e-9).log10()
}

#[cfg(test)]
mod tests {
    use super::{
        band_at, clamp_handle, db_to_y, eq_band_boundaries, freq_to_x, low_cut_at, low_cut_db,
        response_db, response_points, EqPlot, EqPlotActions, DB_MAX, DB_MIN, F_MAX, F_MIN, LC_MAX,
    };
    use iced::keyboard::Modifiers;
    use iced::{Point, Rectangle, Size};
    use totalcontrol_core::channel::{EqBand, EqBandType, InputEq};

    fn bell(gain_db: f32) -> InputEq {
        let mut eq = InputEq::default();
        eq.bands[0] = EqBand {
            band_type: EqBandType::Bell,
            freq_hz: 1_000,
            q: 1.0,
            gain_db,
        };
        eq
    }

    #[test]
    fn bell_peaks_at_its_own_gain() {
        let eq = bell(12.0);
        let db = response_db(&eq, 1_000.0, 48_000.0);
        assert!((db - 12.0).abs() < 0.2, "bell at 1 kHz read {db} dB");
    }

    fn shelf(kind: EqBandType, gain_db: f32, freq_hz: u16, q: f32) -> InputEq {
        let mut eq = InputEq::default();
        eq.bands[0] = EqBand {
            band_type: kind,
            freq_hz,
            q,
            gain_db,
        };
        eq
    }

    #[test]
    fn low_shelf_reaches_its_gain_on_the_plateau_and_half_at_centre() {
        // The desk settings: -5.2 dB low shelf at 98 Hz, Q 1.69.
        let eq = shelf(EqBandType::LowShelf, -5.2, 98, 1.69);
        let plateau = response_db(&eq, 10.0, 48_000.0);
        assert!((plateau + 5.2).abs() < 0.2, "low shelf at 10 Hz read {plateau} dB");
        let centre = response_db(&eq, 98.0, 48_000.0);
        assert!((centre + 2.6).abs() < 0.2, "low shelf at 98 Hz read {centre} dB");
    }

    #[test]
    fn high_shelf_reaches_its_gain_on_the_plateau_and_half_at_centre() {
        let eq = shelf(EqBandType::HighShelf, -9.9, 3_700, 1.0);
        let plateau = response_db(&eq, 18_000.0, 48_000.0);
        assert!((plateau + 9.9).abs() < 0.5, "high shelf at 18 kHz read {plateau} dB");
        let centre = response_db(&eq, 3_700.0, 48_000.0);
        assert!((centre + 4.95).abs() < 0.2, "high shelf at 3.7 kHz read {centre} dB");
    }

    #[test]
    fn shelf_q_changes_the_transition() {
        // Half an octave below the centre a high-Q shelf is already
        // near its plateau while a low-Q shelf is still in transition.
        // The old fixed-slope shelf ignored Q and drew one curve for both.
        let soft = shelf(EqBandType::LowShelf, -5.2, 98, 0.7);
        let hard = shelf(EqBandType::LowShelf, -5.2, 98, 3.0);
        let soft_db = response_db(&soft, 49.0, 48_000.0);
        let hard_db = response_db(&hard, 49.0, 48_000.0);
        assert!(
            hard_db < soft_db - 1.0,
            "Q 3 shelf at 49 Hz read {hard_db} dB, Q 0.7 read {soft_db} dB"
        );
    }

    #[test]
    fn a_default_eq_is_flat_at_one_khz() {
        let eq = InputEq::default();
        let db = response_db(&eq, 1_000.0, 48_000.0);
        assert!(db.abs() < 0.01, "default EQ read {db} dB at 1 kHz");
    }

    #[test]
    fn low_cut_uses_the_expected_slope() {
        let mut eq = InputEq::default();
        eq.low_cut_enabled = true;
        eq.low_cut_freq_hz = 1_000;
        eq.low_cut_slope_db_oct = 24;
        let db = low_cut_db(&eq, 500.0);
        assert!((db + 24.0).abs() < 1.0, "24 dB/oct low cut read {db} dB");
    }

    #[test]
    fn low_cut_off_is_flat() {
        let mut eq = InputEq::default();
        eq.low_cut_freq_hz = 1_000;
        eq.low_cut_slope_db_oct = 24;
        assert_eq!(low_cut_db(&eq, 500.0), 0.0);
    }

    #[test]
    fn colour_boundaries_are_the_log_midpoints_between_bands() {
        // The UCX manual's example: 77 Hz / 3 kHz / 10 kHz.
        let mut eq = InputEq::default();
        eq.bands[0].freq_hz = 77;
        eq.bands[1].freq_hz = 3_000;
        eq.bands[2].freq_hz = 10_000;
        let (low_mid, mid_high) = eq_band_boundaries(&eq);
        assert!((low_mid - 480.6).abs() < 1.0, "low/mid = {low_mid}");
        assert!((mid_high - 5_477.2).abs() < 1.0, "mid/high = {mid_high}");
    }

    #[test]
    fn colour_boundaries_sort_out_of_order_bands() {
        let mut eq = InputEq::default();
        eq.bands[0].freq_hz = 10_000;
        eq.bands[1].freq_hz = 77;
        eq.bands[2].freq_hz = 3_000;
        let (low_mid, mid_high) = eq_band_boundaries(&eq);
        assert!((low_mid - 480.6).abs() < 1.0);
        assert!((mid_high - 5_477.2).abs() < 1.0);
    }

    #[test]
    fn zero_db_sits_in_the_vertical_middle() {
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(100.0, 80.0));
        let middle = db_to_y((DB_MIN + DB_MAX) / 2.0, plot);
        assert!((middle - 60.0).abs() < 0.001);
    }

    #[test]
    fn plot_mapping_round_trips_a_band_position() {
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(200.0, 100.0));
        let pos = Point::new(freq_to_x(1_000.0, plot), db_to_y(6.0, plot));
        let (freq, gain) = band_at(plot, pos);
        assert!((freq as f32 - 1_000.0).abs() < 1.0, "read {freq} Hz");
        assert!((gain - 6.0).abs() < 0.1, "read {gain} dB");
    }

    #[test]
    fn handle_clamps_survive_a_degenerate_plot() {
        // The EQ flyout animates its width; a frame can be narrower than
        // two handle radii.  f32::clamp used to panic there and kill the
        // GUI, so the handle maths must stay finite at width/height 1.
        assert!((clamp_handle(0.0, 31.0, 26.762) - 28.881).abs() < 1e-3);
        let eq = InputEq::default();
        let band = eq.bands[0].clone();
        let plot = EqPlot {
            eq,
            sample_rate: 48_000,
            scale: 1.0,
            modifiers: Modifiers::default(),
            actions: EqPlotActions {
                on_band: Box::new(|_, _, _| ()),
                on_band_reset: Box::new(|_| ()),
                on_band_q: Box::new(|_, _| ()),
                on_low_cut: Box::new(|_| ()),
            },
        };
        let rect = plot.plot_rect(Size::new(1.0, 1.0));
        let p = plot.band_handle(&band, rect);
        assert!(p.x.is_finite() && p.y.is_finite());
        let p = plot.low_cut_handle(rect);
        assert!(p.x.is_finite());
    }

    #[test]
    fn curve_is_cut_at_the_boundary_not_flattened_along_it() {
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(200.0, 100.0));
        // A ramp from -40 dB to +40 dB across the axis: out of
        // range at both ends, inside between the crossings.
        let segments = response_points(plot, |f| {
            let t = (f / F_MIN).ln() / (F_MAX / F_MIN).ln();
            t * 80.0 - 40.0
        });
        assert_eq!(segments.len(), 1, "one visible piece: {segments:?}");
        let segment = &segments[0];
        // Cut off exactly on the boundaries, with no flat run
        // along either edge and nothing outside the plot.
        assert!((segment[0].y - (plot.y + plot.height)).abs() < 0.01);
        assert!((segment.last().unwrap().y - plot.y).abs() < 0.01);
        for window in segment.windows(2) {
            assert!(window[0].y >= plot.y && window[1].y >= plot.y);
            assert!(window[0].y <= plot.y + plot.height);
            assert!(window[1].y <= plot.y + plot.height);
            let flat_on_edge = (window[0].y == window[1].y)
                && (window[0].y == plot.y || window[0].y == plot.y + plot.height);
            assert!(!flat_on_edge, "flattened along the edge: {window:?}");
        }
        // A curve entirely out of range draws nothing.
        assert!(response_points(plot, |_| -100.0).is_empty());
    }

    #[test]
    fn low_cut_curve_is_cut_off_below_the_plot() {
        // A steep low cut dives far below -24 dB at 20 Hz; the
        // drawn curve must end at the bottom boundary there,
        // not run flat along it.
        let mut eq = InputEq::default();
        eq.low_cut_enabled = true;
        eq.low_cut_freq_hz = 100;
        eq.low_cut_slope_db_oct = 24;
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(200.0, 100.0));
        let segments = response_points(plot, |f| response_db(&eq, f, 48_000.0));
        assert!(!segments.is_empty());
        let first = segments.first().unwrap();
        assert!(
            (first[0].y - (plot.y + plot.height)).abs() < 0.01,
            "curve starts on the bottom boundary: {:?}",
            first[0]
        );
        assert!(
            first[1].y < plot.y + plot.height,
            "curve leaves the boundary immediately: {:?}",
            first[1]
        );
        assert!(
            first.iter().any(|p| p.y < plot.y + plot.height - 10.0),
            "curve rises clear of the boundary within a few samples: {first:?}"
        );
    }

    #[test]
    fn low_cut_mapping_stays_inside_the_plot() {
        let plot = Rectangle::new(Point::new(10.0, 20.0), Size::new(200.0, 100.0));
        assert_eq!(low_cut_at(plot, Point::new(plot.x, plot.y)), F_MIN as u16);
        assert_eq!(
            low_cut_at(plot, Point::new(plot.x + plot.width, plot.y)),
            LC_MAX as u16
        );
    }
}
