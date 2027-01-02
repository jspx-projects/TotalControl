//! A rotary knob — TotalMix-style value control (gain, pan) as an
//! alternative to a linear track. Drag vertically to turn it (a literal
//! circular drag is fiddly with a 2D mouse, so — like every DAW's own
//! virtual knobs, this included — "up" and "down" turn it, not tracing
//! an arc), shift-drag for fine adjustment, scroll wheel to nudge (or to
//! nudge only one printed value when the face has two), double-click to
//! reset to default. Same interaction shape as
//! [`super::fader::Fader`], just driving an angle instead of a cap
//! position.

use iced::advanced::text;
use iced::keyboard::Modifiers;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Stroke};
use iced::{alignment, mouse, window, Color, Element, Length, Radians, Rectangle, Renderer, Theme};
use std::time::Instant;

use super::fader::{MeterFrame, DOUBLE_CLICK, FINE_SENSITIVITY, SCROLL_IDLE};
use crate::theme;

/// TotalMix 2.0-style knob: a flat dark disc with a single position tick
/// and its value printed in the middle, rather than a colored arc + needle
/// — see `Bus_design.png`. Sized to read as a real focal point on the
/// strip (roughly what the reference shows relative to the card width),
/// not a small accent.
pub(crate) const DIAMETER: f32 = 42.0;
const BORDER_WIDTH: f32 = 1.5;
/// Every arc segment on a knob — the faint range track and both value arcs —
/// uses this width.
const ARC_WIDTH: f32 = 2.5;
const TICK_LEN: f32 = 5.0;
const TICK_WIDTH: f32 = 1.5;
/// The tick extends past `DIAMETER`'s own edge (see `draw`); the canvas
/// element's actual box (see `knob()`) is padded by this on every side so
/// it doesn't get clipped by the widget's own layout bounds — the drawn
/// circle itself (radius, face, tick — all still sized off `DIAMETER`) is
/// unchanged, just centered in a slightly bigger box.
const MARGIN: f32 = TICK_LEN + 1.0;
/// Vertical drag distance (at `scale == 1.0`) for a full sweep across
/// `range` — independent of the knob's own on-screen size, the same way a
/// real trim pot's turn radius has nothing to do with how far a mouse
/// drags it.
const DRAG_PX: f32 = 150.0;
/// Sweep geometry: clockwise from the positive x-axis (screen convention,
/// so 0=3 o'clock, 90°=6 o'clock/down, 180°=9 o'clock, 270°=12 o'clock).
/// Starting at 135° (lower-left, ~7:30) and sweeping 270° clockwise lands
/// on 45° (lower-right, ~4:30) — the standard knob shape, gap centered on
/// 6 o'clock, indicator pointing straight up at the midpoint value.
const START_DEG: f32 = 135.0;
const SWEEP_DEG: f32 = 270.0;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum HoverTarget {
    #[default]
    None,
    Knob,
    Primary,
    Secondary,
}

pub struct Knob<Message> {
    /// The primary readout value.
    pub value: f32,
    /// The secondary value printed under the primary one, when the label has
    /// two lines.  Wheel input over the secondary readout starts from this
    /// value instead of the primary one.  The knob position is the higher of
    /// the two values.
    pub secondary_value: Option<f32>,
    pub range: (f32, f32),
    /// Printed centered inside the knob face — the reference design has no
    /// separate value readout below it, the knob doubles as the readout.
    /// The primary value is the first line; a second line is the secondary
    /// readout, and each line is its own wheel target.
    pub label: String,
    /// Draws a filled orange arc from the 12-o'clock (center-of-range)
    /// position round to the current value, like the real TotalMix pan
    /// knob (confirmed in a live screenshot: e.g. "L57" shows a gold arc
    /// swept from top toward the left). Only meaningful for knobs whose
    /// range has a centered default — `false` for gain/freq/Q/low-cut,
    /// where TotalMix draws just the plain tick.
    pub arc_from_center: bool,
    /// `true` cuts the disc along the chord between the sweep's two
    /// ends (the lower-left and lower-right rim points at 135° and
    /// 45°): the bottom segment below the chord is not drawn, the
    /// rim stroke ends at the chord, and the canvas is shorter by
    /// exactly that segment — the TotalMix slideout knob (see the
    /// reference Dynamics/EQ panels), where the value's label sits
    /// under the cut. Slideout knobs only; strip knobs keep the
    /// full disc.
    pub truncated_bottom: bool,
    /// Draws the part of the rim between the minimum and the current value
    /// in this color.  `None` leaves the normal neutral rim; the input gain
    /// knob uses the 48 V orange so its position reads at a glance without
    /// tinting the text or filling the face.
    pub level_arc_color: Option<Color>,
    /// Overrides the readout text colour at rest; the hover-lit
    /// white still wins while its line is hovered. `None` leaves
    /// the secondary text colour every other knob uses.
    pub label_color: Option<Color>,
    /// `false` renders a dimmed, inert knob that ignores all mouse
    /// input — for a slot the reference visually has a knob in, but
    /// `totalcontrol-core` has no real control backing yet (e.g.
    /// an Output strip's own pan/balance — see `widgets/strip.rs`'s
    /// `full_strip` doc comment on why that one specifically has no
    /// working control). A knob that's just visually absent (a blank
    /// spacer) reads as "control not built yet"; a knob that's present
    /// but greyed out reads as "not applicable to this channel" — a
    /// clearer, more honest signal than either a working-looking fake or
    /// nothing at all.
    pub interactive: bool,
    /// Wheel step in t-space per line notch, overriding the default
    /// 0.03 (pixels scale by 1/20). The pan/balance knob sets this to
    /// 1/200 of its range so one notch moves the value by exactly 1.
    pub wheel_step: Option<f32>,
    /// `true` when the value is a dB level on the RME fader curve
    /// (trim, FX send and FX return knobs): the wheel then steps in
    /// RME normalised position like a fader (see `fader::WHEEL_STEP_P`),
    /// and `wheel_step` is ignored. Dragging stays linear, as drawn.
    pub db_curve: bool,
    /// `true` maps `value`↔drag-position logarithmically instead of
    /// linearly — for frequency knobs (EQ band freq, low-cut freq),
    /// where `range` spans 20-20,000 Hz. A linear mapping there
    /// compresses almost the entire musically-useful range (20 Hz-2
    /// kHz — bass through low-mid, most of what EQ work actually
    /// targets) into a sliver of the knob's drag travel, while the top
    /// octave (10-20 kHz) alone eats roughly a quarter of it. Every
    /// other knob (pan/gain/Q/pitch/width/trim) stays linear —
    /// correct there, since those values are already additive (dB,
    /// percent, a linear pan position) rather than multiplicative like
    /// frequency. Requires `range` to be strictly positive on both
    /// ends; falls back to linear otherwise rather than taking `ln`
    /// of a non-positive number.
    pub log_scale: bool,
    pub modifiers: Modifiers,
    pub scale: f32,
    /// Scale for the face's printed point sizes.  Ordinarily the
    /// knob's own `scale`, so face text grows with the disc.  The
    /// settings slideout stands its knobs at the full strip knob
    /// size but prints their values at the EQ knobs' point sizes
    /// (`scale * knob_scale`), so there the two scales part.
    pub font_scale: f32,
    /// Point-size offset added to the face tier before
    /// `font_scale`.  The strip pan/balance knob prints one point
    /// below its tier; every other knob leaves it at zero.
    pub label_pt_delta: f32,
    /// A unit indicator (`dB`, `ms`): the knob is a unit knob. It
    /// draws the full dark disc face even when `truncated_bottom`
    /// is set — only the black circle is drawn at the bottom, with
    /// no rim or arc segment there; the rim stays the truncated
    /// arc through the top. The black disc extends to the outer
    /// edge of the rim outline, as wide as the gray arc's outline.
    /// The readout always stands vertically centred on the disc; the unit prints low in the label style
    /// just inside the bottom of the circle, under the value,
    /// clear of it so the two never collapse into each other. The
    /// Dynamics shared gain/attack/release knobs and the settings
    /// send FX knob carry units; every other knob leaves this
    /// `None`.
    pub unit: Option<String>,
    /// Whole-knob changes: drag, click, double-click and wheel input outside
    /// a readout.  The callback receives the knob position, which is the
    /// primary value or the higher value when a secondary value is present.
    pub on_change: Box<dyn Fn(f32) -> Message>,
    /// Wheel input over one printed readout.  `true` is the secondary line.
    /// When absent, a wheel over either line uses `on_change`.
    pub on_readout_change: Option<Box<dyn Fn(bool, f32) -> Message>>,
    pub on_reset: Box<dyn Fn() -> Message>,
}

#[derive(Default)]
pub struct State {
    /// The knob's drawing, rebuilt only when `cache_key` changes (see
    /// `draw`).
    cache: canvas::Cache,
    cache_key: std::cell::Cell<u64>,
    dragging: bool,
    last_click: Option<Instant>,
    /// See `Fader::State::drag_pos` — re-read fresh every move rather than
    /// anchored at press time, so Shift can toggle mid-drag without a jump.
    drag_pos: Option<f32>,
    last_drag_move: Option<Instant>,
    /// See `Fader::State::drag_t` — accumulated across the drag rather
    /// than re-derived from `self.value`, so a batch of several
    /// `CursorMoved` events per rendered frame doesn't drop all but the
    /// last one.
    drag_t: Option<f32>,
    scroll_t: Option<f32>,
    /// Wheel accumulator for a `db_curve` knob, in RME normalised
    /// position (see `State::scroll_t` on the fader).
    scroll_p: Option<f32>,
    /// Which readout the current wheel gesture started on.  A gesture that
    /// moves from one readout to the other starts from that readout's value.
    scroll_readout: Option<bool>,
    last_scroll: Option<Instant>,
    hover: HoverTarget,
    /// See `Fader::State::display` — eases in value changes that didn't
    /// come from this knob's own drag (group selection, scene load).
    display: Option<MeterFrame>,
}

/// Measured readout cells in canvas-local coordinates.  The text is drawn
/// from these same rectangles, so the hover target and the visible line
/// always agree.
struct LabelLayout {
    font_size: f32,
    primary: Rectangle,
    secondary: Option<Rectangle>,
}

impl<Message> Knob<Message> {
    fn value_to_t(&self, value: f32) -> f32 {
        let (lo, hi) = self.range;
        if hi <= lo {
            return 0.0;
        }
        if self.log_scale && lo > 0.0 {
            let (log_lo, log_hi) = (lo.ln(), hi.ln());
            ((value.max(f32::MIN_POSITIVE).ln() - log_lo) / (log_hi - log_lo)).clamp(0.0, 1.0)
        } else {
            ((value - lo) / (hi - lo)).clamp(0.0, 1.0)
        }
    }

    fn t_to_value(&self, t: f32) -> f32 {
        let (lo, hi) = self.range;
        let t = t.clamp(0.0, 1.0);
        if self.log_scale && lo > 0.0 && hi > lo {
            let (log_lo, log_hi) = (lo.ln(), hi.ln());
            (log_lo + t * (log_hi - log_lo)).exp()
        } else {
            lo + t * (hi - lo)
        }
    }

    /// The knob position.  A two-readout knob follows the higher value so
    /// the tick and arc never sit below a visible number.
    fn position_value(&self, primary: f32) -> f32 {
        self.secondary_value
            .map_or(primary, |secondary| primary.max(secondary))
    }

    fn label_parts(&self) -> (&str, Option<&str>) {
        match self.label.split_once('\n') {
            Some((primary, secondary)) => (primary, Some(secondary)),
            None => (self.label.as_str(), None),
        }
    }

    fn label_font_size(chars: usize) -> f32 {
        // Two sizes only: short labels (four characters or fewer)
        // print larger, at 15.  Every longer label prints at the
        // one uniform 13 pt size, one line or two — the reference
        // prints one size for every face value, and the long-label
        // tiers were raised onto that single size (11.0/11.5 first
        // to 12.0/12.5, then to 13.0) so longer values read at the
        // same size as shorter ones.
        if chars <= 4 {
            15.0
        } else {
            13.0
        }
    }

    /// Canvas-local bounds.  `draw` translates the widget into place, so the
    /// cache geometry starts at the origin even though the event bounds do
    /// not.
    fn local_bounds(bounds: Rectangle) -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: bounds.width,
            height: bounds.height,
        }
    }

    /// The disc's centre in `bounds` (canvas-local). A truncated
    /// knob's canvas is shorter than the disc's box, so its centre
    /// keeps the top margin instead of sitting at the box centre:
    /// the disc keeps its size and top position, only the bottom
    /// segment below the chord is gone.
    fn knob_center(&self, bounds: Rectangle) -> iced::Point {
        let center = bounds.center();
        if self.truncated_bottom && self.unit.is_none() {
            iced::Point::new(
                center.x,
                bounds.y + (MARGIN + DIAMETER / 2.0) * self.scale,
            )
        } else {
            center
        }
    }

    /// Radius of the black face disc. A unit knob's disc extends to
    /// the outer edge of the rim outline (`radius + border_w / 2`),
    /// so the black circle is as wide as the gray arc's outline;
    /// every other knob's disc ends at the rim's centre line.
    fn face_radius(&self, radius: f32, border_w: f32) -> f32 {
        if self.unit.is_some() {
            radius + border_w / 2.0
        } else {
            radius
        }
    }

    fn label_layout(&self, bounds: Rectangle) -> LabelLayout {
        let (primary, secondary) = self.label_parts();
        let lines = if secondary.is_some() { 2 } else { 1 };
        let chars = primary
            .chars()
            .count()
            .max(secondary.map(|line| line.chars().count()).unwrap_or(0));
        let font_size = (Self::label_font_size(chars) + self.label_pt_delta) * self.font_scale;
        let line_height = font_size * 1.18;
        // The readout block is always vertically centred on the
        // disc centre, unit knob or not (GUI-SPEC §2.1).
        let center = self.knob_center(bounds);
        let max_width = (DIAMETER - 8.0) * self.scale;
        let min_width = 8.0 * self.scale;
        let cell = |line: &str, index: usize| {
            let width = (line.chars().count() as f32 * font_size * 0.62)
                .clamp(min_width, max_width);
            let y = center.y + (index as f32 - (lines as f32 - 1.0) / 2.0) * line_height;
            Rectangle {
                x: center.x - width / 2.0,
                y: y - line_height / 2.0,
                width,
                height: line_height,
            }
        };
        LabelLayout {
            font_size,
            primary: cell(primary, 0),
            secondary: secondary.map(|line| cell(line, 1)),
        }
    }

    /// Which printed line, if any, is under `position`.  `false` is the
    /// primary line, `true` the secondary one.  A one-line label has no
    /// separate readout target: the whole knob is its target.
    fn readout_at(&self, position: iced::Point, bounds: Rectangle) -> Option<bool> {
        if !self.interactive {
            return None;
        }
        let layout = self.label_layout(bounds);
        if let Some(secondary) = layout.secondary {
            if layout.primary.contains(position) {
                Some(false)
            } else if secondary.contains(position) {
                Some(true)
            } else {
                None
            }
        } else {
            None
        }
    }

    fn hover_at(&self, cursor: mouse::Cursor, bounds: Rectangle) -> HoverTarget {
        if !self.interactive {
            return HoverTarget::None;
        }
        let Some(local) = cursor.position_in(bounds) else {
            return HoverTarget::None;
        };
        match self.readout_at(local, Self::local_bounds(bounds)) {
            Some(false) => HoverTarget::Primary,
            Some(true) => HoverTarget::Secondary,
            None => HoverTarget::Knob,
        }
    }
}

fn angle_of(t: f32) -> Radians {
    Radians((START_DEG + t.clamp(0.0, 1.0) * SWEEP_DEG).to_radians())
}

impl<Message> canvas::Program<Message> for Knob<Message> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if !self.interactive {
            return None;
        }
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = cursor.position_over(bounds)?;
                let now = Instant::now();
                let is_double = state
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < DOUBLE_CLICK);

                if is_double {
                    state.dragging = false;
                    state.last_click = None;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    return Some(canvas::Action::publish((self.on_reset)()).and_capture());
                }
                state.last_click = Some(now);
                state.dragging = true;
                state.last_drag_move = Some(now);
                state.drag_pos = Some(pos.y);
                state.drag_t = Some(self.value_to_t(self.position_value(self.value)));
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // A drag whose release was lost: this move is plain
                // hover now, not a continuation. Clear the stale drag
                // instead of following the pointer without a button.
                if crate::widgets::fader::lost_release(
                    state.dragging,
                    state.last_drag_move,
                    Instant::now(),
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    state.display = None;
                }
                if !state.dragging {
                    let hover = self.hover_at(cursor, bounds);
                    if hover == state.hover {
                        return None;
                    }
                    state.hover = hover;
                    return Some(canvas::Action::request_redraw());
                }
                let pos = cursor.land().position()?;
                let prev_y = state.drag_pos.unwrap_or(pos.y);
                let screen_dt = -(pos.y - prev_y) / (DRAG_PX * self.scale);
                let mult = if self.modifiers.shift() {
                    FINE_SENSITIVITY
                } else {
                    1.0
                };
                let base_t = state
                    .drag_t
                    .unwrap_or_else(|| self.value_to_t(self.position_value(self.value)));
                let t = (base_t + screen_dt * mult).clamp(0.0, 1.0);
                state.drag_pos = Some(pos.y);
                state.last_drag_move = Some(Instant::now());
                state.drag_t = Some(t);
                Some(canvas::Action::publish((self.on_change)(self.t_to_value(t))).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorLeft) => {
                if crate::widgets::fader::lost_release(
                    state.dragging,
                    state.last_drag_move,
                    Instant::now(),
                    false,
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    state.display = None;
                }
                if state.hover == HoverTarget::None {
                    return None;
                }
                state.hover = HoverTarget::None;
                Some(canvas::Action::request_redraw())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if !state.dragging {
                    return None;
                }
                let released = state
                    .drag_t
                    .map(|t| self.t_to_value(t))
                    .unwrap_or_else(|| self.position_value(self.value));
                state.dragging = false;
                state.drag_pos = None;
                state.drag_t = None;
                state.last_drag_move = None;
                state.display = if self.secondary_value.is_some() {
                    None
                } else {
                    Some(MeterFrame::still(released))
                };
                None
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if !cursor.is_over(bounds) {
                    return None;
                }
                // Ctrl+scroll never nudges a value here — see the
                // identical guard in `Fader::update`.
                if self.modifiers.control() {
                    return None;
                }
                let (dy, base_step) = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => (*y, self.wheel_step.unwrap_or(0.03)),
                    mouse::ScrollDelta::Pixels { y, .. } => {
                        (*y, self.wheel_step.map_or(0.0015, |s| s / 20.0))
                    }
                };
                if dy == 0.0 {
                    return None;
                }
                let local = Self::local_bounds(bounds);
                let target = cursor
                    .position_in(bounds)
                    .and_then(|position| self.readout_at(position, local))
                    .filter(|_| self.on_readout_change.is_some());
                state.hover = match target {
                    Some(false) => HoverTarget::Primary,
                    Some(true) => HoverTarget::Secondary,
                    None => HoverTarget::Knob,
                };
                let value = match target {
                    Some(true) => self.secondary_value.unwrap_or(self.value),
                    Some(false) => self.value,
                    None => self.position_value(self.value),
                };
                let now = Instant::now();
                let fresh_gesture = state
                    .last_scroll
                    .is_none_or(|t| now.duration_since(t) > SCROLL_IDLE)
                    || state.scroll_readout != target;
                let value = if self.db_curve {
                    // A dB level on the RME fader curve: step in
                    // normalised position like a fader (Pixels are
                    // twentieths of a detent), clamped to this knob's
                    // range. The drag position stays the linear one.
                    let notches = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / 20.0,
                    };
                    let base_p = if fresh_gesture {
                        crate::osc_rme::fader_norm(value)
                    } else {
                        state
                            .scroll_p
                            .unwrap_or_else(|| crate::osc_rme::fader_norm(value))
                    };
                    let p = super::fader::wheel_p(base_p, notches, self.modifiers.shift());
                    state.scroll_p = Some(p);
                    let db = crate::osc_rme::fader_db(p).clamp(self.range.0, self.range.1);
                    if state.dragging {
                        state.drag_t = Some(self.value_to_t(db));
                    }
                    state.scroll_t = None;
                    db
                } else {
                    let mult = if self.modifiers.shift() { 0.25 } else { 1.0 };
                    let base_t = if fresh_gesture {
                        self.value_to_t(value)
                    } else {
                        state.scroll_t.unwrap_or_else(|| self.value_to_t(value))
                    };
                    let t = (base_t + dy * base_step * mult).clamp(0.0, 1.0);
                    state.scroll_t = Some(t);
                    state.scroll_p = None;
                    if state.dragging {
                        state.drag_t = Some(t);
                    }
                    self.t_to_value(t)
                };
                state.scroll_readout = target;
                state.last_scroll = Some(now);
                let message = match (target, self.on_readout_change.as_ref()) {
                    (Some(side), Some(change)) => change(side, value),
                    _ => (self.on_change)(value),
                };
                Some(canvas::Action::publish(message).and_capture())
            }
            // See `Fader::update`'s identical arm.
            canvas::Event::Window(window::Event::RedrawRequested(now)) => {
                if crate::widgets::fader::lost_release(
                    state.dragging,
                    state.last_drag_move,
                    *now,
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    state.display = None;
                }
                if state.dragging {
                    return None;
                }
                let display = state.display.get_or_insert_with(|| MeterFrame::still(self.value));
                if (self.value_to_t(display.value) - self.value_to_t(self.value)).abs()
                    > crate::widgets::fader::PAINT_EPSILON
                {
                    *display = MeterFrame {
                        prev: display.at(*now),
                        value: self.value,
                        peak: self.value,
                        peak_since: *now,
                        since: *now,
                    };
                }
                if display.is_settling(*now) {
                    Some(canvas::Action::request_redraw_at(
                        *now + std::time::Duration::from_millis(
                            crate::widgets::fader::METER_FRAME_MS,
                        ),
                    ))
                } else {
                    None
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
        let position_display = if state.dragging {
            state
                .drag_t
                .map(|t| self.t_to_value(t))
                .unwrap_or_else(|| self.position_value(self.value))
        } else {
            self.position_value(
                state
                    .display
                    .map(|d| d.at(Instant::now()))
                    .unwrap_or(self.value),
            )
        };
        // Everything below is a pure function of these: so the geometry is
        // built once and reused until one of them changes. A mixer has
        // dozens of knobs and nearly all of them sit still, yet each was
        // re-tessellated on every redraw (a measurable slice of the frame).
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            position_display.to_bits().hash(&mut h);
            self.secondary_value.map(f32::to_bits).hash(&mut h);
            self.label.hash(&mut h);
            self.unit.hash(&mut h);
            self.scale.to_bits().hash(&mut h);
            self.font_scale.to_bits().hash(&mut h);
            (
                state.dragging,
                self.interactive,
                self.arc_from_center,
                self.truncated_bottom,
                state.hover,
            )
                .hash(&mut h);
            // The arc colour itself, not just its presence: a knob
            // whose colour changes (FX arcs gray off, coloured on)
            // must invalidate its cached geometry.
            self.level_arc_color
                .map(|c| [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()])
                .hash(&mut h);
            (bounds.width.to_bits(), bounds.height.to_bits()).hash(&mut h);
            h.finish()
        };
        if state.cache_key.replace(key) != key {
            state.cache.clear();
        }
        let geometry = state.cache.draw(renderer, bounds.size(), |frame| {
            let center = self.knob_center(Self::local_bounds(bounds));
            let radius = (DIAMETER / 2.0) * self.scale;
            let border_w = BORDER_WIDTH * self.scale;
            let face_radius = self.face_radius(radius, border_w);
            let tick_len = TICK_LEN * self.scale;

            let t = self.value_to_t(position_display);
            // Dims everything but the face (which is already dark enough not
            // to need it) when `!interactive` — a faded knob reads as "not
            // applicable here" at a glance, without a second visual language
            // to design for.
            let dim = if self.interactive { 1.0 } else { 0.4 };

            // Face — flat filled disc, near-black like the reference's knob
            // plastic. Used to flip to near-white while dragging (mirroring
            // the fader cap's own drag-lit look), but on a knob that's small
            // enough for the label text to fill most of the face, a full
            // light/dark flip blew the label away entirely — user report:
            // "ça s'allume en blanc, ça fait qu'on voit plus rien." A subtle
            // lighten instead keeps the face dark enough that the label/tick/
            // arc below don't need their own dragging-only color flip to stay
            // readable — one visual state to reason about, not two.
            const DRAG_LIGHTEN: f32 = 0.24;
            const HOVER_LIGHTEN: f32 = 0.08;
            let face_color = if state.dragging {
                theme::blend(theme::knob_face(), Color::WHITE, DRAG_LIGHTEN)
            } else if state.hover != HoverTarget::None {
                theme::blend(theme::knob_face(), Color::WHITE, HOVER_LIGHTEN)
            } else {
                theme::knob_face()
            };
            // The disc's rim points at the sweep's two ends: the
            // chord between them is the truncated knob's cut, and
            // the arc between them (through the top) is its rim.
            let rim_start = angle_of(0.0).0;
            let rim_end = angle_of(1.0).0;
            // A unit knob always draws the full disc face: its unit
            // stands just inside the bottom of the circle, where a
            // truncated knob has no face. The rim still follows
            // `truncated_bottom`: a truncated slideout knob's rim
            // is the arc through the top only, with no segment at
            // the bottom — the black disc alone closes the circle.
            let truncated = self.truncated_bottom && self.unit.is_none();
            if truncated {
                let start_point = iced::Point::new(
                    center.x + rim_start.cos() * radius,
                    center.y + rim_start.sin() * radius,
                );
                frame.fill(
                    &Path::new(|b| {
                        b.move_to(start_point);
                        b.arc(canvas::path::Arc {
                            center,
                            radius,
                            start_angle: Radians(rim_start),
                            end_angle: Radians(rim_end),
                        });
                        b.line_to(start_point);
                    }),
                    face_color,
                );
            } else {
                frame.fill(&Path::circle(center, face_radius.max(1.0)), face_color);
            }
            // Hover brightens the rim only slightly: a full white
            // ring swamped the value arc drawn on it (the default
            // arc colour is white itself).
            let border_color = if self.interactive && state.hover != HoverTarget::None {
                theme::blend(theme::knob_border(), theme::text_sec(), 0.18)
            } else {
                Color { a: dim, ..theme::knob_border() }
            };
            if self.truncated_bottom {
                frame.stroke(
                    &Path::new(|b| {
                        b.arc(canvas::path::Arc {
                            center,
                            radius,
                            start_angle: Radians(rim_start),
                            end_angle: Radians(rim_end),
                        })
                    }),
                    Stroke::default()
                        .with_color(border_color)
                        .with_width(border_w),
                );
            } else {
                frame.stroke(
                    &Path::circle(center, radius.max(1.0)),
                    Stroke::default()
                        .with_color(border_color)
                        .with_width(border_w),
                );
            }

            // Range track: the full knob sweep, always present while the
            // control is live.  The value arc below is drawn on top of it,
            // so the setting is read relative to the whole range instead
            // of as a floating mark.  (User guideline: every knob has the
            // circle segment.)
            if self.interactive {
                let start_angle = angle_of(0.0).0;
                let end_angle = angle_of(1.0).0;
                frame.stroke(
                    &Path::new(|b| {
                        b.arc(canvas::path::Arc {
                            center,
                            radius,
                            start_angle: Radians(start_angle),
                            end_angle: Radians(end_angle),
                        })
                    }),
                    Stroke::default()
                        .with_color(Color {
                            a: 0.22,
                            ..theme::text_sec()
                        })
                        .with_width(ARC_WIDTH * self.scale),
                );
            }

            // Value arc along the rim: the turned part of the outline.
            // A centered arc (balance/pan) uses the same color but starts at
            // 12 o'clock, so the minimum-to-value arc is skipped there.
            if let Some(color) = self.level_arc_color {
                if self.interactive && !self.arc_from_center && t > 0.0 {
                    let start_angle = angle_of(0.0).0;
                    let end_angle = angle_of(t).0;
                    frame.stroke(
                        &Path::new(|b| {
                            b.arc(canvas::path::Arc {
                                center,
                                radius,
                                start_angle: Radians(start_angle),
                                end_angle: Radians(end_angle),
                            })
                        }),
                        Stroke::default()
                            // The colour's own alpha carries the
                            // desaturation (`theme::muted`): multiply
                            // it in, never overwrite it, or a muted
                            // arc (a bypassed EQ band, an off low cut)
                            // renders at full saturation.
                            .with_color(Color { a: dim * color.a, ..color })
                            .with_width(ARC_WIDTH * self.scale),
                    );
                }
            }

            // Orange arc from the centered (t=0.5) position round to the
            // current value — the real TotalMix pan-knob signature (see
            // `arc_from_center`'s doc comment). Skipped when `!interactive`
            // even if `arc_from_center` is set — there's no real value behind
            // it to point at (see `interactive`'s own doc comment), and an
            // arc implies a live reading a dimmed, inert knob shouldn't.
            if self.arc_from_center && self.interactive {
                let center_angle = angle_of(0.5).0;
                let value_angle = angle_of(t).0;
                let (start_angle, end_angle) = if center_angle <= value_angle {
                    (center_angle, value_angle)
                } else {
                    (value_angle, center_angle)
                };
                frame.stroke(
                    &Path::new(|b| {
                        b.arc(canvas::path::Arc {
                            center,
                            radius,
                            start_angle: Radians(start_angle),
                            end_angle: Radians(end_angle),
                        })
                    }),
                    Stroke::default()
                        .with_color({
                            let c = self.level_arc_color.unwrap_or(theme::ACCENT);
                            Color { a: dim * c.a, ..c }
                        })
                        .with_width(ARC_WIDTH * self.scale),
                );
            }

            // A single tick at the current angle, poking out past the rim —
            // the precise readout the label text backs up, not a full needle
            // or arc fill (see `Bus_design.png`: just a mark at 12 o'clock
            // when centered). No dragging-only color flip needed here or on
            // the label below (see `face_color`'s own doc comment) — both
            // stay their normal color regardless of drag state.
            let angle = angle_of(t).0;
            let (pc, ps) = (angle.cos(), angle.sin());
            frame.stroke(
                &Path::line(
                    iced::Point::new(center.x + pc * (radius - border_w), center.y + ps * (radius - border_w)),
                    iced::Point::new(center.x + pc * (radius + tick_len), center.y + ps * (radius + tick_len)),
                ),
                Stroke::default()
                    .with_color(Color { a: dim, ..theme::text_sec() })
                    .with_width(TICK_WIDTH * self.scale),
            );

            // Value labels, centered in the face — the knob doubles as its
            // own readout instead of a separate text element below it.
            // A linked gain pair prints two lines; each line is drawn from
            // the same measured cell used by the wheel hit test. The line
            // under the pointer lights up white; the other dims. At rest
            // a line sits in the secondary text colour, the brightness
            // of a slideout tab's glyph at rest.
            let (primary, secondary) = self.label_parts();
            let layout = self.label_layout(Self::local_bounds(bounds));
            let alpha = |is_secondary: bool| {
                if !self.interactive {
                    1.0
                } else if state.hover == HoverTarget::Primary {
                    if is_secondary { 0.55 } else { 1.0 }
                } else if state.hover == HoverTarget::Secondary {
                    if is_secondary { 1.0 } else { 0.55 }
                } else {
                    1.0
                }
            };
            let lit = |is_secondary: bool| {
                self.interactive
                    && ((is_secondary && state.hover == HoverTarget::Secondary)
                        || (!is_secondary && state.hover == HoverTarget::Primary))
            };
            let mut draw_line = |line: &str, cell: Rectangle, is_secondary: bool| {
                let base = if lit(is_secondary) {
                    Color::WHITE
                } else {
                    self.label_color.unwrap_or_else(theme::text_sec)
                };
                frame.fill_text(canvas::Text {
                    content: line.to_owned(),
                    position: iced::Point::new(center.x, cell.y + cell.height / 2.0),
                    color: Color {
                        // As on the value arc: a muted label colour's
                        // alpha is the desaturation, multiplied in.
                        a: dim * alpha(is_secondary) * base.a,
                        ..base
                    },
                    size: layout.font_size.into(),
                    line_height: text::LineHeight::Absolute(iced::Pixels(cell.height)),
                    align_x: text::Alignment::Center,
                    align_y: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            };
            draw_line(primary, layout.primary, false);
            if let (Some(line), Some(cell)) = (secondary, layout.secondary) {
                draw_line(line, cell, true);
            }

            // The unit indicator: the label style (secondary text
            // at the small label size) low inside the bottom of
            // the full disc, moved down clear of the centred
            // readout so value and unit never collapse into each
            // other (GUI-SPEC §2.1).
            if let Some(unit) = &self.unit {
                let unit_size = theme::TEXT_XS * self.font_scale;
                let base = self.label_color.unwrap_or_else(theme::text_sec);
                frame.fill_text(canvas::Text {
                    content: unit.clone(),
                    position: iced::Point::new(
                        center.x,
                        center.y + face_radius - unit_size * 0.68,
                    ),
                    color: Color { a: dim * base.a, ..base },
                    size: unit_size.into(),
                    align_x: text::Alignment::Center,
                    align_y: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }

        });
        vec![geometry]
    }

    fn mouse_interaction(
        &self,
        _state: &State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        // Same as the fader: no grab hand over the controls.
        mouse::Interaction::None
    }
}

/// A knob's total footprint (at `scale == 1.0`).
pub(crate) const BOX_SIZE: f32 = DIAMETER + MARGIN * 2.0;

/// The truncated knob's canvas height, scale 1: the full box less
/// the disc segment below the chord between the sweep's ends. The
/// ends stand at 135° and 45° (screen convention), so the chord
/// lies at centre + r·sin45° and the cut segment is
/// r·(1 − sin45°) high — on a diameter of 42, about 6.15. The
/// bottom margin the tick needs at the sweep's extremes
/// (`MARGIN − TICK_LEN·sin45°`) is inside what remains, so the
/// saving is exactly the cut segment. The slideout grid's
/// knob-box height (`totalcontrol_layout::Slideouts::knob_box_h`)
/// is this box at the slideout knob scale.
pub(crate) const TRUNCATED_BOX_SIZE: f32 =
    BOX_SIZE - (DIAMETER / 2.0) * (1.0 - std::f32::consts::FRAC_1_SQRT_2);

pub fn knob<'a, Message: 'a>(knob: Knob<Message>) -> Element<'a, Message>
where
    Message: Clone,
{
    let size = BOX_SIZE * knob.scale;
    let height = if knob.truncated_bottom && knob.unit.is_none() {
        TRUNCATED_BOX_SIZE * knob.scale
    } else {
        size
    };
    Canvas::new(knob)
        .width(Length::Fixed(size))
        .height(Length::Fixed(height))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_knob(range: (f32, f32), log_scale: bool) -> Knob<()> {
        Knob {
            value: range.0,
            range,
            label: String::new(),
            secondary_value: None,
            on_readout_change: None,
            arc_from_center: false,
            truncated_bottom: false,
            level_arc_color: None,
            label_color: None,
            interactive: true,
            wheel_step: None,
            db_curve: false,
            log_scale,
            modifiers: Modifiers::default(),
            scale: 1.0,
            font_scale: 1.0,
            label_pt_delta: 0.0,
            unit: None,
            on_change: Box::new(|_| ()),
            on_reset: Box::new(|| ()),
        }
    }

    fn readout_knob(label: &'static str) -> Knob<&'static str> {
        Knob {
            value: 20.0,
            range: (0.0, 65.0),
            label: label.into(),
            secondary_value: label.contains('\n').then_some(40.0),
            on_readout_change: Some(Box::new(|secondary, _| {
                if secondary { "secondary" } else { "primary" }
            })),
            arc_from_center: false,
            truncated_bottom: false,
            level_arc_color: None,
            label_color: None,
            interactive: true,
            wheel_step: None,
            db_curve: false,
            log_scale: false,
            modifiers: Modifiers::default(),
            scale: 1.0,
            font_scale: 1.0,
            label_pt_delta: 0.0,
            unit: None,
            on_change: Box::new(|_| "whole"),
            on_reset: Box::new(|| "reset"),
        }
    }

    fn wheel_at<Message>(knob: &Knob<Message>, position: iced::Point) -> Message {
        let mut state = State::default();
        let bounds = Rectangle {
            x: 100.0,
            y: 50.0,
            width: BOX_SIZE,
            height: BOX_SIZE,
        };
        let event = canvas::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
        });
        canvas::Program::update(
            knob,
            &mut state,
            &event,
            bounds,
            mouse::Cursor::Available(position),
        )
        .expect("wheel action")
        .into_inner()
        .0
        .expect("message")
    }

    #[test]
    fn two_readouts_are_separate_wheel_targets() {
        let knob = readout_knob("20\n40");
        let local = Knob::<()>::local_bounds(Rectangle {
            x: 0.0,
            y: 0.0,
            width: BOX_SIZE,
            height: BOX_SIZE,
        });
        let layout = knob.label_layout(local);
        let primary = layout.primary.center();
        let secondary = layout.secondary.expect("second readout").center();

        assert_eq!(
            wheel_at(&knob, iced::Point::new(100.0 + primary.x, 50.0 + primary.y)),
            "primary"
        );
        assert_eq!(
            wheel_at(&knob, iced::Point::new(100.0 + secondary.x, 50.0 + secondary.y)),
            "secondary"
        );
        assert_eq!(wheel_at(&knob, iced::Point::new(101.0, 51.0)), "whole");
    }

    #[test]
    fn knob_position_follows_the_higher_readout() {
        let knob = readout_knob("20\n40");
        assert_eq!(knob.position_value(20.0), 40.0);
        assert_eq!(knob.position_value(40.0), 40.0);
        assert_eq!(knob.position_value(50.0), 50.0);

        let single = readout_knob("20");
        assert_eq!(single.position_value(20.0), 20.0);
    }

    #[test]
    fn whole_knob_wheel_starts_from_the_knob_position() {
        let knob = Knob {
            value: 20.0,
            range: (0.0, 65.0),
            label: "20\n40".into(),
            secondary_value: Some(40.0),
            on_readout_change: None,
            arc_from_center: false,
            truncated_bottom: false,
            level_arc_color: None,
            label_color: None,
            interactive: true,
            wheel_step: None,
            db_curve: false,
            log_scale: false,
            modifiers: Modifiers::default(),
            scale: 1.0,
            font_scale: 1.0,
            label_pt_delta: 0.0,
            unit: None,
            on_change: Box::new(|v| v),
            on_reset: Box::new(|| 0.0),
        };
        let next = wheel_at(&knob, iced::Point::new(101.0, 51.0));
        assert!(
            next > 40.0,
            "whole-knob wheel must start from the higher readout, got {next}"
        );
    }

    #[test]
    fn a_db_curve_knob_wheel_steps_on_the_rme_curve() {
        // Trim/FX send/FX return knobs carry a dB level on the fader
        // curve: one notch at -20 dB moves about 0.6 dB, Shift a
        // quarter of that, and the wheel stops at the top of the range.
        let db_knob = |value: f32, modifiers: Modifiers| Knob {
            value,
            range: (-65.0, 0.0),
            label: String::new(),
            secondary_value: None,
            on_readout_change: None,
            arc_from_center: false,
            truncated_bottom: false,
            level_arc_color: None,
            label_color: None,
            interactive: true,
            wheel_step: None,
            db_curve: true,
            log_scale: false,
            modifiers,
            scale: 1.0,
            font_scale: 1.0,
            label_pt_delta: 0.0,
            unit: None,
            on_change: Box::new(|v| v),
            on_reset: Box::new(|| 0.0),
        };
        let knob = db_knob(-20.0, Modifiers::default());
        let next = wheel_at(&knob, iced::Point::new(101.0, 51.0));
        assert!(
            (next - -19.38).abs() < 0.05,
            "one notch from -20 dB must land near -19.38 dB, got {next}"
        );

        let fine = db_knob(-20.0, Modifiers::SHIFT);
        let next = wheel_at(&fine, iced::Point::new(101.0, 51.0));
        assert!(
            (next - -19.85).abs() < 0.05,
            "Shift notch from -20 dB must land near -19.85 dB, got {next}"
        );

        let top = db_knob(0.0, Modifiers::default());
        assert_eq!(wheel_at(&top, iced::Point::new(101.0, 51.0)), 0.0);
    }

    #[test]
    fn one_readout_keeps_the_whole_knob_as_its_target() {
        let knob = readout_knob("20");
        assert_eq!(
            wheel_at(
                &knob,
                iced::Point::new(100.0 + BOX_SIZE / 2.0, 50.0 + BOX_SIZE / 2.0)
            ),
            "whole"
        );
    }

    #[test]
    fn log_scale_midpoint_t_is_the_geometric_not_arithmetic_mean() {
        // A linear-mapped 20-20,000 Hz knob would put t=0.5 at 10,010 Hz
        // (the arithmetic mean) — exactly the bug this field fixes: the
        // entire bass/low-mid range (20 Hz-2 kHz) would be squeezed into
        // a sliver of the knob's travel. Logarithmic mapping puts t=0.5
        // at the *geometric* mean instead (~632 Hz for this range).
        let k = test_knob((20.0, 20_000.0), true);
        let midpoint = k.t_to_value(0.5);
        let geometric_mean = (20.0f32 * 20_000.0).sqrt();
        assert!(
            (midpoint - geometric_mean).abs() < 1.0,
            "expected ~{geometric_mean} (geometric mean), got {midpoint}"
        );
        assert!(
            midpoint < 10_010.0 - 1000.0,
            "midpoint {midpoint} should be far below the arithmetic mean 10,010"
        );
    }

    #[test]
    fn log_scale_round_trips_value_and_t() {
        let k = test_knob((20.0, 20_000.0), true);
        for hz in [20.0, 100.0, 1000.0, 5000.0, 20_000.0] {
            let t = k.value_to_t(hz);
            let back = k.t_to_value(t);
            assert!((back - hz).abs() / hz < 0.001, "hz={hz} round-tripped to {back}");
        }
    }

    #[test]
    fn non_log_knob_stays_linear() {
        // A pan/gain-style knob (log_scale: false) must be completely
        // unaffected — the midpoint is the plain arithmetic mean.
        let k = test_knob((-100.0, 100.0), false);
        assert_eq!(k.t_to_value(0.5), 0.0);
    }

    #[test]
    fn angle_at_zero_is_start_angle() {
        let a = angle_of(0.0);
        assert!((a.0 - START_DEG.to_radians()).abs() < 1e-5);
    }

    #[test]
    fn angle_at_one_is_full_sweep() {
        let a = angle_of(1.0);
        assert!((a.0 - (START_DEG + SWEEP_DEG).to_radians()).abs() < 1e-5);
    }

    #[test]
    fn angle_at_half_is_the_midpoint() {
        let a = angle_of(0.5);
        let expected = (START_DEG + SWEEP_DEG / 2.0).to_radians();
        assert!((a.0 - expected).abs() < 1e-5);
    }

    #[test]
    fn angle_clamps_out_of_range_t() {
        assert_eq!(angle_of(-1.0).0, angle_of(0.0).0);
        assert_eq!(angle_of(2.0).0, angle_of(1.0).0);
    }

    #[test]
    fn long_labels_print_at_one_uniform_size() {
        // Short labels larger; every longer label one size, so a
        // value like "-12.4" reads at the same face size as a
        // two-line or longer one.
        assert_eq!(Knob::<&str>::label_font_size(4), 15.0);
        assert_eq!(Knob::<&str>::label_font_size(5), 13.0);
        assert_eq!(Knob::<&str>::label_font_size(6), 13.0);
        assert_eq!(Knob::<&str>::label_font_size(9), 13.0);
    }

    #[test]
    fn a_point_delta_prints_one_point_below_the_tier() {
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: BOX_SIZE,
            height: BOX_SIZE,
        };
        let mut k = test_knob((0.0, 10.0), false);
        k.label = "L57".into();
        assert_eq!(k.label_layout(bounds).font_size, 15.0);
        k.label_pt_delta = -1.0;
        assert_eq!(k.label_layout(bounds).font_size, 14.0);
    }

    #[test]
    fn a_unit_knob_centres_its_value_on_the_disc() {
        // The readout is always vertically centred on the disc,
        // unit knob or not; the unit stands low inside the bottom
        // of the full disc, clear of the centred value.
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: BOX_SIZE,
            height: BOX_SIZE,
        };
        let mut k = test_knob((0.0, 10.0), false);
        k.label = "0.0".into();
        let plain_y = k.label_layout(bounds).primary.center().y;
        assert!((plain_y - BOX_SIZE / 2.0).abs() < 1e-3);
        k.unit = Some("dB".to_string());
        let unit_y = k.label_layout(bounds).primary.center().y;
        assert!(
            (unit_y - plain_y).abs() < 1e-3,
            "unit knob value must stay centred, got {unit_y} vs plain {plain_y}"
        );
    }

    #[test]
    fn truncated_box_saves_exactly_the_cut_segment() {
        let segment = (DIAMETER / 2.0) * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        assert!((TRUNCATED_BOX_SIZE - (BOX_SIZE - segment)).abs() < 1e-4);
        assert!(TRUNCATED_BOX_SIZE < BOX_SIZE);
    }

    #[test]
    fn truncated_label_stays_on_the_disc_centre() {
        // The truncated canvas is shorter, but the disc keeps its
        // top position: the label centre is the disc centre
        // (top margin + radius), not the shorter box's centre.
        let mut k = test_knob((0.0, 10.0), false);
        k.label = "5.0".into();
        k.truncated_bottom = true;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: BOX_SIZE,
            height: TRUNCATED_BOX_SIZE,
        };
        let layout = k.label_layout(bounds);
        let centre_y = layout.primary.y + layout.primary.height / 2.0;
        assert!((centre_y - (MARGIN + DIAMETER / 2.0)).abs() < 1e-3);
    }

    #[test]
    fn every_knob_kind_centres_its_readout_on_the_disc() {
        // The law (GUI-SPEC \u00a72.1): on every knob kind \u2014 plain,
        // truncated, unit, two-line, the pan knob's point offset, a
        // scaled slideout knob \u2014 the readout stands centred on the
        // disc in both directions: the cell centre horizontally, and
        // the block (the line itself, or the midpoint of two lines)
        // vertically.
        let check = |k: &Knob<()>, bounds: Rectangle, what: &str| {
            let layout = k.label_layout(bounds);
            let disc = k.knob_center(bounds);
            let primary = layout.primary.center();
            assert!(
                (primary.x - disc.x).abs() < 1e-3,
                "{what}: readout x {} is not the disc centre x {disc}",
                primary.x
            );
            let block_y = match layout.secondary {
                Some(secondary) => (primary.y + secondary.center().y) / 2.0,
                None => primary.y,
            };
            assert!(
                (block_y - disc.y).abs() < 1e-3,
                "{what}: readout block y {block_y} is not the disc centre y {}",
                disc.y
            );
        };
        let full = |scale: f32| Rectangle {
            x: 0.0,
            y: 0.0,
            width: BOX_SIZE * scale,
            height: BOX_SIZE * scale,
        };
        let mut plain = test_knob((0.0, 10.0), false);
        plain.label = "0.0".into();
        check(&plain, full(1.0), "plain");

        let mut truncated = test_knob((0.0, 65.0), false);
        truncated.label = "12.0".into();
        truncated.truncated_bottom = true;
        check(
            &truncated,
            Rectangle {
                width: BOX_SIZE,
                height: TRUNCATED_BOX_SIZE,
                ..full(1.0)
            },
            "truncated",
        );

        let mut unit = test_knob((0.0, 10.0), false);
        unit.label = "-0.0".into();
        unit.truncated_bottom = true;
        unit.unit = Some("dB".to_string());
        check(&unit, full(1.0), "unit");

        let mut two_line = test_knob((0.0, 65.0), false);
        two_line.label = "12.0\n24.0".into();
        check(&two_line, full(1.0), "two-line");

        let mut pan = test_knob((-1.0, 1.0), false);
        pan.label = "C".into();
        pan.label_pt_delta = -1.0;
        check(&pan, full(1.0), "pan point offset");

        let mut scaled = test_knob((0.0, 65.0), false);
        scaled.label = "-12.5".into();
        scaled.truncated_bottom = true;
        scaled.scale = 1.7;
        scaled.font_scale = 1.53;
        check(
            &scaled,
            Rectangle {
                width: BOX_SIZE * 1.7,
                height: TRUNCATED_BOX_SIZE * 1.7,
                ..full(1.7)
            },
            "scaled truncated",
        );
    }

    #[test]
    fn a_unit_disc_reaches_the_rim_outer_edge() {
        // A unit knob's black disc is as wide as the rim outline:
        // out to the rim stroke's outer edge. Every other knob's
        // disc ends at the rim's centre line.
        let mut k = test_knob((0.0, 10.0), false);
        assert!((k.face_radius(21.0, 1.5) - 21.0).abs() < 1e-6);
        k.unit = Some("ms".to_string());
        assert!((k.face_radius(21.0, 1.5) - 21.75).abs() < 1e-6);
    }
}
