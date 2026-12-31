//! Custom vertical fader + VU meter, drawn and driven entirely through a
//! [`canvas::Program`] — the one widget egui's built-in slider couldn't give
//! us (shift-drag fine range, scroll-wheel nudge, double-click reset).

use iced::advanced::text as advanced_text;
use iced::keyboard::Modifiers;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::{mouse, window, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::device_service::MeterSnapshot;
use crate::theme;
use crate::widgets::layout::{MIDDLE_H, MONO_BAR_RATIO};

fn trim_factor(db: f32) -> f32 {
    10f32.powf(db.clamp(-65.0, 0.0) / 20.0)
}

fn hash_of(f: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f(&mut h);
    h.finish()
}

/// Whether meters are interpolated and redrawn *between* ticks, at the
/// display's refresh rate. Measured 2026-10-22 (release build, mixer view,
/// signal on every meter): 19 % of a core with it, 5.5 % without. Every
/// one of those in-between redraws walks the whole window, and with a
/// signal playing they ran continuously. Off: a meter moves once per tick,
/// and the tick is fast enough (30 Hz, `app::TICK_ACTIVE`) that it still
/// reads as motion; the cap's easing after an outside change keeps its own
/// short animation.
/// Meters interpolate between tick keyframes in their own canvas, which
/// asks for extra redraws only while it is still catching up.  The view
/// itself does not need to be rebuilt for that, so a live signal no longer
/// forces the whole mixer to redraw at the meter rate.
const INTERPOLATE_METERS: bool = true;

/// How long a meter keyframe transition takes to visually settle.  It is
/// a little longer than the meter frame interval (`METER_FRAME_MS`,
/// 67 ms) so consecutive keyframes overlap and the canvas redraws
/// continuously while a signal is live.  The cap shares this easing;
/// 80 ms keeps its trail behind a remote drag small without making
/// meter motion steppy.
const METER_INTERP_MS: f32 = 80.0;

/// How often a moving bus-driven meter schedules its next canvas frame.
/// Every frame is a whole-window present: the wgpu backend has no damage
/// tracking, so the compositor recomposites the whole screen for each one.
/// 15 fps still reads as continuous motion for a VU, and the bus itself is
/// updated at the device rate, so a frame always shows a current value.
pub(crate) const METER_FRAME_MS: u64 = 67;

/// While the service reports a live signal but the drawn level did not move
/// far enough to change a pixel (a steady tone, a held note), the canvas
/// only re-reads the shared snapshot this often instead of asking for
/// another 15 fps frame.
const METER_STILL_POLL_MS: u64 = 100;

/// A level or cap change smaller than this fraction of the drawn travel is
/// invisible: compare in `vol_to_t` space, the mapping both the meter bar
/// and the fader cap use.  0.001 of a 400 px travel is well under a pixel.
pub(crate) const PAINT_EPSILON: f32 = 0.001;

/// Whether a value moved far enough along the tapered travel to change a
/// pixel.  Without this, a decaying peak re-armed the meter's next frame
/// (and so a whole-window present) on every tick.
/// Whether a drag lost its release: still dragging, no press or move
/// input for over 400 ms, and the cursor is no longer over the widget.
/// A live drag always has recent moves inside the bounds.
pub(crate) fn lost_release(dragging: bool, last_move: Option<Instant>, now: Instant, over: bool) -> bool {
    dragging
        && !over
        && last_move.is_some_and(|t| now.duration_since(t) > Duration::from_millis(400))
}

fn paint_moved(before: f32, after: f32) -> bool {
    (vol_to_t(before) - vol_to_t(after)).abs() > PAINT_EPSILON
}

/// Which channel a fader's meter reads from the device-service bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusSlot {
    Input(usize),
    Playback(usize),
    Output(usize),
}

/// A meter's ease-out keyframe pair — the ballistics in `app.rs` only
/// compute a new value once per `Tick` (50ms), which reads as a stair-step
/// rather than motion if drawn as-is. `Fader`/`VuMeter` interpolate between
/// `prev` and `value` using their own draw-time `Instant::now()` instead of
/// the single stale snapshot `view()` was built with, and self-drive extra
/// redraws while still catching up (`canvas::Action::request_redraw()`),
/// settling back to the normal `Tick`-driven redraw rate once caught up —
/// full-refresh-rate motion without polling the device or rebuilding the
/// view any more often than before.
#[derive(Clone, Copy, Debug)]
pub struct MeterFrame {
    pub prev: f32,
    pub value: f32,
    /// Held peak marker, independent of the bar's fast fall.
    pub peak: f32,
    /// When `peak` was last set, for the peak-hold fall-off in the bus path.
    pub peak_since: Instant,
    pub since: Instant,
}

impl MeterFrame {
    /// A meter with no in-flight transition.
    pub fn still(value: f32) -> Self {
        Self {
            prev: value,
            value,
            peak: value,
            peak_since: Instant::now(),
            since: Instant::now(),
        }
    }

    /// What a meter shows at `now`: the interpolated value, or (not
    /// interpolating, `INTERPOLATE_METERS`) simply the newest one.
    pub(crate) fn shown(&self, now: Instant) -> f32 {
        if INTERPOLATE_METERS {
            self.at(now)
        } else {
            self.value
        }
    }

    pub(crate) fn at(&self, now: Instant) -> f32 {
        self.at_with(now, METER_INTERP_MS)
    }

    pub(crate) fn at_with(&self, now: Instant, interp_ms: f32) -> f32 {
        let t = (now.duration_since(self.since).as_secs_f32() * 1000.0 / interp_ms).clamp(0.0, 1.0);
        self.prev + (self.value - self.prev) * t
    }

    pub(crate) fn is_settling(&self, now: Instant) -> bool {
        self.is_settling_with(now, METER_INTERP_MS)
    }

    pub(crate) fn is_settling_with(&self, now: Instant, interp_ms: f32) -> bool {
        (self.value - self.prev).abs() > f32::EPSILON
            && now.duration_since(self.since).as_secs_f32() * 1000.0 < interp_ms
    }
}

/// The meter and the dB ruler share one column — the meter is a
/// translucent color wash filling the whole column, and the ruler's
/// numbers are drawn centered *on top of* it, like TotalMix — rather
/// than two separate side-by-side strips. The fader itself gets its own
/// column right next to it, sharing the ruler's tick marks (see
/// `draw_ruler`). Narrowed from `30` — that used to be sized for a
/// slim 7px pill *plus* the numbers in their own lane beside it; once
/// the numbers moved to sit on top of a full-width wash instead (see
/// `draw_meter`'s own doc comment — a live screenshot showed this is
/// what the reference actually does), the column only needs to be as
/// wide as the widest 2-digit label, not pill-width + gap + label-width
/// added together. The old, wider value was quietly pushing the fader
/// (and everything to its right — the icon column, the dB readout) well
/// past where the reference puts them.
///
/// These, and every other pixel constant in this file, are the sizes at
/// `scale == 1.0` (`theme::SCALE_DEFAULT`) — every widget here takes a
/// `scale` field/parameter and multiplies it in at both draw time and
/// hit-test time, so the window's adaptive scale (see
/// `app::recompute_ui_scale`) stays in sync between what's drawn and
/// what's clickable.
/// Narrowed again, 22→17, after the numbers-on-top-of-the-wash change
/// above made the wider value's original justification (room for a
/// pill *and* a label side by side) moot — 17px is the tightest this
/// goes before clipping a 2-digit label at `theme::TEXT_MICRO`, checked
/// via a live screenshot rather than guessed.
///
/// Width of the VU column.  The level text is printed inside it, so this
/// is also the full ruler width; the space to the track is left to the
/// level marks, which run from this column's right edge.
pub(crate) const METER_W: f32 = 13.0;
const METER_RULER_W: f32 = METER_W;
/// Gap between the two bars of a linked pair in the full strip's
/// meter column.
pub(crate) const BAR_GAP: f32 = 2.0;
/// Length of a collapsed level stripe at scale 1, the same on a
/// mono channel and on a linked pair.
const COLLAPSED_STRIPE_LEN: f32 = 3.15;
/// Gap between a collapsed stripe's inner end and the VU bar's
/// outer edge, at scale 1: stripes start a little off the bar.
const COLLAPSED_STRIPE_GAP: f32 = 1.5;
/// Space between the VU column and the fader track.  The horizontal level
/// marks cross it; a narrower VU therefore gives longer marks.
const GAP: f32 = 13.0;
const TRACK_W: f32 = 26.0;
/// Width a strip fader canvas needs to show the full meter/track group.
/// `strip::STRIP_W` and the compact tab column are sized against this.
#[cfg(test)]
pub(crate) const FADER_GROUP_W: f32 = METER_RULER_W + GAP + TRACK_W;
pub(crate) const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How far the pointer may move with Shift held before the press becomes a
/// fine drag instead of a group click.
const SHIFT_DRAG_PX: f32 = 2.0;
/// Gap after the last `WheelScrolled` event that means "this is a new
/// gesture" rather than a continuation — wheel scrolling has no
/// press/release framing to mark that boundary explicitly.
pub(crate) const SCROLL_IDLE: Duration = Duration::from_millis(200);
/// Shift-drag sensitivity reduction: cursor travel over the whole track
/// only moves the value by this fraction of what a normal drag would.
/// Earlier this remapped `range` to a narrow absolute value window instead
/// (cap tracking the cursor 1:1 inside a "zoomed" scale) — that made the
/// cap's screen position discontinuous the instant the drag ended and the
/// range snapped back to full, and moved the unity reference dot along
/// with it. A plain relative-delta scale-down has no such range to snap.
pub(crate) const FINE_SENSITIVITY: f32 = 0.15;
/// Magnetic snap zone around the unity/default reference mark, in pixels
/// at `scale == 1.0` — landing within this many pixels of it while
/// dragging snaps the cap exactly onto it, like a detent on a real
/// console fader. Small movements inside the zone re-snap back to
/// center (since the accumulator is re-seeded at the snapped value each
/// time), so leaving it takes a deliberate move past the edge rather
/// than the value drifting off by a pixel.
const SNAP_PX: f32 = 2.0;

/// Fader travel is dB-tapered (like real hardware / TotalMix), not linear
/// amplitude — a power curve (t = 1 - x^K, x = db/FLOOR_DB) gives generous
/// resolution near unity and compresses the bottom into silence, without
/// the sharp knee a two-segment mapping produces (which crowded the
/// 0/-6/-10 ruler ticks together). The track spans FLOOR_DB .. +6 dB
/// (TOP_DB), TotalMix's fader range.
const FLOOR_DB: f32 = -65.0;
/// The cap has a physical half-height, so its centre cannot travel all the
/// way to the track end.  This fraction is reserved at each end; the bottom
/// 0.5 dB is remapped into it so the lowest cap position reads -64.5 dB,
/// with -65 dB reserved for the `inf` value below that.
const CAP_T: f32 = (CAP_H / 2.0) / MIDDLE_H;
const FADER_BOTTOM_DB: f32 = -64.5;
/// The fader's top: +6 dB (2.0 linear) like TotalMix, not 0 dB.
const TOP_DB: f32 = 6.0;
const TAPER_K: f32 = 0.6;

fn db_to_t(db: f32) -> f32 {
    let db = db.clamp(FLOOR_DB, TOP_DB);
    if db <= FADER_BOTTOM_DB {
        // The short cap-hidden segment below the last visible position.
        let x = (db - FLOOR_DB) / (FADER_BOTTOM_DB - FLOOR_DB);
        return (x * CAP_T).clamp(0.0, CAP_T);
    }
    let x = ((db - TOP_DB) / (FADER_BOTTOM_DB - TOP_DB)).clamp(0.0, 1.0);
    let t = (1.0 - x.powf(TAPER_K)).clamp(0.0, 1.0);
    CAP_T + (1.0 - CAP_T) * t
}

fn t_to_db(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= CAP_T {
        return FLOOR_DB + (t / CAP_T) * (FADER_BOTTOM_DB - FLOOR_DB);
    }
    let x = (1.0 - (t - CAP_T) / (1.0 - CAP_T)).powf(1.0 / TAPER_K);
    (TOP_DB + x * (FADER_BOTTOM_DB - TOP_DB)).clamp(FADER_BOTTOM_DB, TOP_DB)
}

pub(crate) fn vol_to_t(vol: f32) -> f32 {
    if vol <= 0.0 {
        0.0
    } else {
        db_to_t(20.0 * vol.log10())
    }
}

/// Colour of a meter segment at `vol` (linear amplitude), matching the
/// three bands TotalMix uses: green below -3 dB, yellow from -3 dB to 0 dB,
/// red above 0 dB.
fn meter_zone_color(vol: f32) -> Color {
    let db = if vol > 0.0 {
        20.0 * vol.log10()
    } else {
        FLOOR_DB
    };
    if db > 0.0 {
        theme::mred()
    } else if db > -3.0 {
        theme::ysim()
    } else {
        theme::mgreen()
    }
}

fn is_overload(peak: f32) -> bool {
    20.0 * peak.max(f32::MIN_POSITIVE).log10() >= OVR_DB
}

fn meter_y(r: Rectangle, db: f32) -> f32 {
    r.y + r.height - r.height * db_to_t(db)
}

pub(crate) fn t_to_vol(t: f32) -> f32 {
    if t <= 0.0 {
        0.0
    } else {
        let db = t_to_db(t);
        // Unity snap in the dB domain: a converted level strictly
        // within 0.06 dB of 0 dB publishes exactly unity.
        let db = if db.abs() < 0.06 { 0.0 } else { db };
        (10f32.powf(db / 20.0)).clamp(0.0, 2.0)
    }
}

/// One wheel notch, in RME normalised fader position `p` (`f = p * 1023`).
/// Eight fader units per notch. Through the RME curve
/// ([`crate::osc_rme::fader_db`]) that is about 1.2 dB at the bottom of the
/// throw, 0.6 dB at -20 dB and 0.3 dB at and above the -6 dB knee — the
/// level-dependent step TotalMix shows. Drawing and dragging keep the
/// tapered `t` above; only the wheel steps in `p`.
pub(crate) const WHEEL_STEP_P: f32 = 8.0 / 1023.0;
/// Shift+wheel divides the step by this factor, on every wheel law here.
pub(crate) const WHEEL_SHIFT_DIV: f32 = 4.0;

/// Linear amplitude to RME normalised position. Zero is the bottom.
pub(crate) fn vol_to_p(vol: f32) -> f32 {
    if vol <= 0.0 {
        0.0
    } else {
        crate::osc_rme::fader_norm(20.0 * vol.log10())
    }
}

/// RME normalised position to linear amplitude, clamped to the fader range.
pub(crate) fn p_to_vol(p: f32) -> f32 {
    let db = crate::osc_rme::fader_db(p);
    if db <= FLOOR_DB {
        0.0
    } else {
        (10f32.powf(db / 20.0)).clamp(0.0, 2.0)
    }
}

/// One wheel step in `p` space: `notches` detents (trackpad pixels are
/// scaled to detents by the caller), Shift dividing the step by four.
pub(crate) fn wheel_p(start_p: f32, notches: f32, shift: bool) -> f32 {
    let div = if shift { WHEEL_SHIFT_DIV } else { 1.0 };
    (start_p + notches * WHEEL_STEP_P / div).clamp(0.0, 1.0)
}

/// Logical (unscaled) left edge of the meter and fader track inside the
/// fader canvas.
#[derive(Clone, Copy, Debug)]
pub struct FaderColumns {
    pub meter_x: f32,
    pub track_x: f32,
}

pub struct Fader<Message> {
    pub value: f32,
    pub range: (f32, f32),
    pub default_value: f32,
    pub meter: MeterFrame,
    /// Whether `meter` reflects a real reading on this backend — see
    /// `draw_meter`'s doc comment. Irrelevant when `show_meter` is `false`.
    pub meter_available: bool,
    /// The right channel's own meter, `Some` only for a LINKED stereo
    /// pair's combined strip — splits the single meter column into two
    /// thin side-by-side bars instead of showing just `meter`'s (left/
    /// even channel's) level alone. `None` for every unlinked/mono
    /// strip, unaffected.
    pub meter2: Option<MeterFrame>,
    pub meter2_available: bool,
    /// When the device service owns metering, the canvas reads the shared
    /// bus directly on its own redraws instead of taking levels from the
    /// view.  `None` keeps the old path (direct backend on the UI thread).
    pub bus: Option<(Arc<Mutex<MeterSnapshot>>, BusSlot)>,
    /// Trim in dB applied to bus meter values (0 for outputs).
    pub meter_trim: f32,
    pub height: f32,
    /// Extra top inset for a fader without its own meter column — used by
    /// the thin trim/FX fader so its top lines up with the main fader.
    pub top_inset: f32,
    pub show_meter: bool,
    /// The colour of the filled part of the rail, below the cap. The strip's
    /// main fader uses the default light `FADER`; the thin FX fader uses the
    /// send/return colour, so raising it colours the channel itself.
    pub fill: Color,
    /// Width of the dark fader slot in canvas-local logical units.  The
    /// channel fader and the thin FX fader use the same effective width.
    pub slot_w: f32,
    /// Background of the VU well.  The strip passes a tone slightly darker
    /// than its own card, so the meter reads as part of the channel rather
    /// than as a black cut-out.
    pub meter_bg: Color,
    /// Extra width (at `scale == 1.0`... no, already-scaled pixels, same
    /// as every other field here) that exists *outside* this canvas's own
    /// bounds but should still count when centering the track — the strip
    /// card's icon column (gear/EQ/T), a `row!` sibling that shrinks this
    /// canvas's own `Length::Fill` allocation without the canvas ever
    /// knowing it's there. Ignored when `show_meter` is `false` (the
    /// Matrix view's compact fader, which has no such sibling — always
    /// `0.0` from that call site). See `layout_x`'s own doc comment for
    /// why this is needed at all, not just cosmetic tuning.
    pub reserved_right: f32,
    /// Explicit meter/track columns for the strip layout.  `None` keeps the
    /// derived layout used by the compact/matrix fader.
    pub columns: Option<FaderColumns>,
    pub modifiers: Modifiers,
    pub scale: f32,
    /// `false` skips drawing the groove/cap entirely — the click/drag/
    /// wheel/double-click logic all stay fully live (the whole canvas
    /// still counts as "over track", see `layout_x`'s `!show_meter`
    /// branch), just invisible. Used by the Matrix view's crosspoint
    /// cells: a bare numeric dB label (see `label`) is the only visible
    /// thing, with a full drag-to-adjust fader hidden behind it —
    /// "hidden mini-fader" rather than a second, visually-competing
    /// control bolted onto the same cell.
    pub show_track: bool,
    /// Drawn centered in the canvas when set, regardless of
    /// `show_track` — the Matrix view's own cell text (e.g. "-9.8"),
    /// left empty by every strip fader (`None`).
    pub label: Option<String>,
    pub label_color: Color,
    /// Canvas width when `show_meter` is `false` — ignored otherwise
    /// (a strip's own fader always fills its row, see `fader()`).
    /// Matters for real click/drag hit-testing, not just visuals: the
    /// whole canvas counts as "over track" when there's no meter
    /// column to exclude (`layout_x`'s `!show_meter` branch), so this
    /// is the actual clickable width, not just a cosmetic size. Used
    /// to be hardcoded to `TRACK_W` regardless of caller, leaving the
    /// Matrix view's cells with a ~26px hit target inside a visually
    /// larger 40px cell — small residual gap between "looks clickable"
    /// and "is clickable" that a matching width closes for free.
    pub compact_width: f32,
    pub on_press: Box<dyn Fn(f32, Option<(f32, f32)>) -> Message>,
    pub on_drag: Box<dyn Fn(f32) -> Message>,
    pub on_release: Box<dyn Fn() -> Message>,
    pub on_reset: Box<dyn Fn() -> Message>,
    /// Shift+click picks the strip for the temporary fader group (or for
    /// the group being edited) instead of starting a drag.  `None` on a
    /// fader that does not belong to a strip.
    pub on_select: Option<Box<dyn Fn() -> Message>>,
    /// While a group session is open, any click picks the strip, not only
    /// Shift+click.
    pub click_selects: bool,
    /// Fader-link edit session: only a click on the cap itself picks
    /// the strip.  A click elsewhere on the track falls through to the
    /// normal press/drag handling.
    pub cap_select_only: bool,
    /// The storage-group colour this fader's cap carries, if any.
    pub cap_tint: Option<Color>,
}

impl<Message> Fader<Message> {
    /// Left edge of the meter/ruler column and of the track, both in
    /// canvas-local x — laid out left-to-right as `[meter+ruler][gap]
    /// [track]`, matching the real TotalMix reference: the dB numbers are
    /// printed directly on the VU meter itself (see `draw_ruler` drawing
    /// on top of `draw_meter`'s same rect) and that combined column sits
    /// to the *left* of the fader, not the right — confirmed via a live
    /// screenshot at high zoom showing an actual green meter-fill segment
    /// low in that left column, right next to the fader rail. An earlier
    /// pass in this file had these swapped (`[track][meter+ruler]`,
    /// meter on the right) from a shallower read of a narrower crop that
    /// missed the live fill entirely — the user caught it.
    ///
    /// The *group* used to be centered on `bounds_width` alone — correct
    /// for keeping the meter/ruler on-screen (that was this fix's
    /// original point), but it centers the track on this *canvas's* own
    /// bounds, not the strip's. Since the strip's icon column
    /// (`reserved_right`) shrinks the canvas without the canvas knowing,
    /// the true center of the strip's content sits to the *right* of the
    /// canvas's own center — self-centering the group left the track a
    /// couple pixels right of the strip's real center (confirmed via a
    /// live screenshot pixel measurement: cap center 1.5-2px off from the
    /// card's true center), which the user then caught by eye. Centering
    /// the *track specifically* — not the meter+track group — on
    /// `(bounds_width + reserved_right) / 2` fixes that: the meter just
    /// goes wherever `GAP` puts it to the track's left, with a safety
    /// clamp for narrow bounds identical in spirit to the original
    /// negative-x fix this replaced (never let the meter go negative;
    /// shift the whole group right instead of letting it clip).
    fn layout_x(&self, bounds_width: f32) -> (f32, f32) {
        if let Some(columns) = self.columns {
            return (columns.track_x * self.scale, columns.meter_x * self.scale);
        }
        let true_center = (bounds_width + self.reserved_right) / 2.0;
        let track_x = true_center - (TRACK_W * self.scale) / 2.0;
        if !self.show_meter {
            // No meter, no `reserved_right` sibling either (see that
            // field's own doc comment) — plain self-centering, exactly
            // the pre-fix behavior for the Matrix view's compact fader.
            return (track_x.max(0.0), 0.0);
        }
        let meter_x = track_x - (METER_RULER_W + GAP) * self.scale;
        if meter_x < 0.0 {
            (track_x - meter_x, 0.0)
        } else {
            (track_x, meter_x)
        }
    }

    /// True if `pos_x` — in the same (parent/absolute) coordinate space as
    /// the `bounds` a `canvas::Program` method receives, hence `bounds_x`
    /// to normalize it — falls on the track side of the meter/track gap.
    /// The meter/ruler column is a read-only VU display, not part of the
    /// control surface, even though it shares this canvas with the track.
    /// Every input handler that cares where on the canvas the cursor is
    /// (press, wheel, the grab cursor) goes through this one spot instead
    /// of repeating the boundary math, so a future change to the layout
    /// constants can't leave one of them checking a stale boundary.
    fn is_over_track(&self, pos_x: f32, bounds_x: f32, bounds_width: f32) -> bool {
        let (track_x, _) = self.layout_x(bounds_width);
        pos_x - bounds_x >= track_x - (GAP / 2.0) * self.scale
    }
}

/// Read one channel (and, for a linked pair, its right neighbour) from the
/// shared meter bus.
fn bus_levels(
    snapshot: &MeterSnapshot,
    slot: BusSlot,
    stereo: bool,
) -> (f32, f32, Option<bool>, Option<(f32, f32, Option<bool>)>) {
    // The one tap selection for the drawn bars: the Post FX switch,
    // published on the bus, reads the post-effects arrays where the
    // backend carries them.  Playback has one tap either way.
    let post = snapshot.post_fx && snapshot.post_fx_available;
    let (levels, peaks, ovr, index) = match slot {
        BusSlot::Input(i) => {
            if post {
                (
                    &snapshot.inputs_post,
                    &snapshot.input_peaks_post,
                    snapshot.input_ovr.as_ref(),
                    i,
                )
            } else {
                (
                    &snapshot.inputs,
                    &snapshot.input_peaks,
                    snapshot.input_ovr.as_ref(),
                    i,
                )
            }
        }
        BusSlot::Playback(i) => (
            &snapshot.playbacks,
            &snapshot.playback_peaks,
            snapshot.playback_ovr.as_ref(),
            i,
        ),
        BusSlot::Output(i) => {
            if post {
                (
                    &snapshot.outputs_post,
                    &snapshot.output_peaks_post,
                    snapshot.output_ovr.as_ref(),
                    i,
                )
            } else {
                (
                    &snapshot.outputs,
                    &snapshot.output_peaks,
                    snapshot.output_ovr.as_ref(),
                    i,
                )
            }
        }
    };
    let level = |i: usize| levels.get(i).copied().unwrap_or(0.0);
    let peak = |i: usize| peaks.get(i).copied().unwrap_or(0.0);
    let ovr_at = |i: usize| ovr.and_then(|flags| flags.get(i).copied());
    let right = stereo.then(|| (level(index + 1), peak(index + 1), ovr_at(index + 1)));
    (level(index), peak(index), ovr_at(index), right)
}

/// Meter ballistics of TotalMix FX for one device, measured on its own
/// meters: how fast a falling RMS bar comes down, how long a peak line
/// holds, and how fast the line falls after the hold.  They differ per
/// device, so each backend names its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterBallistics {
    pub bar_release_db_s: f32,
    pub peak_hold_s: f32,
    pub peak_release_db_s: f32,
    /// Sine RMS correction (+3 dB) on the RMS bar fill and the RMS
    /// numeric readout. The user's RMS +3dB setting; devices measure
    /// with it on, as TotalMix FX defaults.
    pub rms_plus_3db: bool,
}

impl MeterBallistics {
    /// TotalMix FX measured on a UCX: 10 dB/s and a two-second hold.
    /// This is the reference set, and the default for the devices
    /// nobody has measured yet (generic-audit U1: the name must not
    /// claim every device is a UCX).
    pub const TOTALMIX_REFERENCE: Self = Self {
        bar_release_db_s: 10.0,
        peak_hold_s: 2.0,
        peak_release_db_s: 10.0,
        rms_plus_3db: true,
    };
    /// TotalMix FX on a UC (firmware 133, Windows, screen capture against
    /// the USB meter pages): the RMS bar falls 25 dB/s, the rate of the
    /// device's own RMS integrator, and keeps that rate below the RMS
    /// word's floor; the peak line holds two seconds, then falls 15 dB/s.
    pub const TOTALMIX_UC: Self = Self {
        bar_release_db_s: 25.0,
        peak_hold_s: 2.0,
        peak_release_db_s: 15.0,
        rms_plus_3db: true,
    };
}

impl Default for MeterBallistics {
    fn default() -> Self {
        Self::TOTALMIX_REFERENCE
    }
}

/// Advance a bus-driven meter by one canvas frame.  Rising levels are drawn
/// on the frame they arrive; falling levels and a disconnected device fall
/// at the device's bar release instead of freezing or snapping to zero.
///
/// The bus already carries the device's own RMS integrator, so a bus frame
/// is not eased (`prev == value`): the release runs from the level drawn on
/// the previous frame over the time since then, which keeps it at
/// `release_db_s` whatever the frame rate.  Easing on top of it restarted
/// every frame and slowed a 10 dB/s fall to 1.3 dB/s at 16 ms frames and
/// 5.3 dB/s at `METER_FRAME_MS`.
fn advance_bus(
    old: MeterFrame,
    value: f32,
    peak: f32,
    connected: bool,
    ballistics: MeterBallistics,
    now: Instant,
) -> MeterFrame {
    let current = old.value;
    let target = if connected { value } else { 0.0 };
    let value = if target >= current {
        target
    } else {
        let elapsed = now.duration_since(old.since).as_secs_f32();
        let fall = 10f32.powf(-ballistics.bar_release_db_s * elapsed / 20.0);
        (current * fall).max(target)
    };
    // The peak line's hold and fall live here, in the one place every
    // bus producer's raw peak word passes through: the snapshot carries
    // the raw peak, the canvas holds it for `peak_hold_s` and then lets
    // it fall at `peak_release_db_s`, never below the raw peak or the bar.
    let raw_peak = peak.max(value).max(0.0);
    let (peak, peak_since) = if raw_peak >= old.peak {
        (raw_peak, now)
    } else if now.duration_since(old.peak_since).as_secs_f32() <= ballistics.peak_hold_s {
        (old.peak, old.peak_since)
    } else {
        let elapsed = now.duration_since(old.since).as_secs_f32();
        let fall = 10f32.powf(-ballistics.peak_release_db_s * elapsed / 20.0);
        let falling = (old.peak * fall).max(raw_peak);
        if falling <= raw_peak {
            (raw_peak, now)
        } else {
            (falling, old.peak_since)
        }
    };
    MeterFrame {
        prev: value,
        value,
        peak,
        peak_since,
        since: now,
    }
}

#[derive(Default)]
pub struct State {
    /// The parts of the drawing that do not move with the signal, each
    /// rebuilt only when its key changes: the dB ruler (size and scale
    /// only) and the rail with its cap (value, default, range, drag). A
    /// mixer has ~70 faders and nearly all of them sit still, yet each
    /// re-tessellated its ruler text and rail on every redraw.
    track_cache: canvas::Cache,
    track_key: std::cell::Cell<u64>,
    /// The meter's static chrome: the dark well behind the level and the
    /// N/A dashes. Cached like the ruler and track so a live signal only
    /// re-tessellates nothing — the level itself is drawn with plain
    /// rectangles.
    meter_cache: canvas::Cache,
    meter_key: std::cell::Cell<u64>,
    dragging: bool,
    /// The pointer is over the track side (not the meter column) and no
    /// drag is running: the cap brightens slightly, like a hovered knob.
    hover: bool,
    last_click: Option<Instant>,
    /// A Shift+press on the track, held until it either becomes a fine drag
    /// (the pointer moves) or a group click (it is released in place):
    /// `(press y, value under the press)`.
    pending_shift: Option<(f32, f32, Instant)>,
    /// A second press inside the double-click window, held until it
    /// either becomes a drag (the pointer moves) or a reset (released
    /// in place): `(press y, press instant)`.  Firing the reset on
    /// the press itself made a quick re-grab to drag jump the fader.
    pending_double: Option<(f32, Instant)>,
    /// Last cursor Y seen during an active drag. Each move applies the
    /// delta since this point (scaled by `FINE_SENSITIVITY` while Shift is
    /// held) rather than an absolute cursor-to-value mapping, and is
    /// re-read fresh every move — so Shift can be pressed or released
    /// mid-drag and the cap keeps going from wherever it already was,
    /// instead of jumping (which a fixed press-time anchor, or falling
    /// back to absolute cursor tracking, would both cause).
    drag_pos: Option<f32>,
    /// Tapered position accumulated across the current drag. A real mouse
    /// fires several `CursorMoved` events per rendered frame — `self.value`
    /// only reflects the *last frame's* published value, so basing each
    /// event's target on `self.value` silently drops every event but the
    /// last one in a batch (each recomputes from the same stale baseline
    /// instead of building on what the previous event in that same batch
    /// already published). Accumulating here instead, in widget-local
    /// state that persists across every event regardless of render
    /// timing, makes the cap track the cursor 1:1 no matter how events
    /// happen to batch.
    drag_t: Option<f32>,
    /// When the current drag last saw press or move input. A release
    /// lost to focus loss mid-drag would otherwise strand `dragging`
    /// forever, freezing every external update at the pressed value;
    /// the redraw handler recovers from that (see there).
    last_drag_move: Option<Instant>,
    /// Same accumulator problem as `drag_t`, for wheel-scroll nudges — a
    /// fast trackpad swipe fires many `Pixels` events per gesture, easily
    /// several per rendered frame. No press/release frames a scroll
    /// gesture the way a drag does, so a gesture boundary is inferred from
    /// an idle gap instead (`SCROLL_IDLE`). Held in RME normalised
    /// position, the space the wheel steps in (see `WHEEL_STEP_P`).
    scroll_p: Option<f32>,
    last_scroll: Option<Instant>,
    /// Latest meter frames read from the shared bus, updated on the canvas's
    /// own redraws and never through a view rebuild.
    bus: Option<BusState>,
}

struct BusState {
    left: MeterFrame,
    right: Option<MeterFrame>,
    ovr: Option<bool>,
    right_ovr: Option<bool>,
}

impl<Message> canvas::Program<Message> for Fader<Message> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let track_top = if self.show_meter {
            meter_top_reserve(self.scale)
        } else {
            0.0
        } + self.top_inset;
        let track_height = (bounds.height - track_top).max(1.0);
        let locate = |y: f32| -> f32 {
            let (lo, hi) = self.range;
            let screen_t =
                1.0 - ((y - bounds.y - track_top) / track_height).clamp(0.0, 1.0);
            let (t_lo, t_hi) = (vol_to_t(lo), vol_to_t(hi));
            t_to_vol(t_lo + screen_t * (t_hi - t_lo))
        };
        let over_track = |cursor: mouse::Cursor| {
            cursor
                .position_over(bounds)
                .is_some_and(|pos| self.is_over_track(pos.x, bounds.x, bounds.width))
        };

        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if self.click_selects {
                    // A group session is open: a click on *this* fader picks
                    // the strip.  The bounds check is essential: without it
                    // the first fader in the tree would capture every press
                    // in the window and no other control could be clicked.
                    // In a fader-link session only a click on the cap
                    // itself picks the strip; elsewhere the press falls
                    // through to the normal drag handling below.
                    let pos = cursor.position_over(bounds);
                    if pos.is_none() {
                        return None;
                    }
                    let on_cap = if self.cap_select_only {
                        let pos = pos.unwrap();
                        let (lo, hi) = self.range;
                        let (t_lo, t_hi) = (vol_to_t(lo), vol_to_t(hi));
                        let screen_t = if (t_hi - t_lo).abs() > f32::EPSILON {
                            ((vol_to_t(self.value) - t_lo) / (t_hi - t_lo)).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let cap_y = bounds.y + track_top + (1.0 - screen_t) * track_height;
                        (pos.y - cap_y).abs() <= 14.0 * self.scale
                    } else {
                        true
                    };
                    if on_cap {
                        log::debug!("fader: click selects the strip");
                        return self.on_select.as_ref().map(|on_select| {
                            canvas::Action::publish(on_select()).and_capture()
                        });
                    }
                }
                if self.modifiers.shift() {
                    // Deferred: a Shift+click groups the strip, a
                    // Shift+drag is still fine adjustment. Off the track
                    // there is nothing to drag, so group immediately.
                    let pos = cursor.position_over(bounds)?;
                    if !self.is_over_track(pos.x, bounds.x, bounds.width) {
                        return self.on_select.as_ref().map(|on_select| {
                            canvas::Action::publish(on_select()).and_capture()
                        });
                    }
                    // A press grabs the cap where it is (see the plain
                    // press below): the pending value is the current one.
                    state.pending_shift = Some((pos.y, self.value, Instant::now()));
                    return Some(canvas::Action::capture());
                }
                let pos = cursor.position_over(bounds)?;
                if !self.is_over_track(pos.x, bounds.x, bounds.width) {
                    return None;
                }
                let now = Instant::now();
                let is_double = state
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < DOUBLE_CLICK);

                if is_double {
                    // Held, not fired: a re-grab that turns into a
                    // drag must not jump.  The reset publishes only
                    // if the press is released in place (below).
                    state.last_click = None;
                    state.pending_double = Some((pos.y, now));
                    return Some(canvas::Action::capture());
                }
                state.last_click = Some(now);
                state.dragging = true;
                state.last_drag_move = Some(now);

                // Every press grabs the cap where it is: the drag is
                // relative to the press point from the current value.
                // A click on the track never jumps the fader to the
                // clicked position. Nothing is published until the
                // pointer actually moves.
                state.drag_pos = Some(pos.y);
                state.drag_t = Some(vol_to_t(self.value));
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some((press_y, press_at)) = state.pending_double {
                    if press_at.elapsed() > Duration::from_millis(400) {
                        state.pending_double = None;
                        return Some(canvas::Action::capture());
                    }
                    let pos = cursor.land().position()?;
                    if (pos.y - press_y).abs() < SHIFT_DRAG_PX * self.scale {
                        return Some(canvas::Action::capture());
                    }
                    // The pointer moved: a re-grab to drag, starting
                    // from the value under the press.  Fall through to
                    // the ordinary drag handling below.
                    state.pending_double = None;
                    state.dragging = true;
                    state.last_drag_move = Some(Instant::now());
                    state.drag_pos = Some(press_y);
                    state.drag_t = Some(vol_to_t(self.value));
                }
                if let Some((press_y, press_value, press_at)) = state.pending_shift {
                    // A shift press whose release was lost must not
                    // convert a later plain hover into a fine drag from
                    // the stale press value.
                    if press_at.elapsed() > Duration::from_millis(400) {
                        state.pending_shift = None;
                        return Some(canvas::Action::capture());
                    }
                    let pos = cursor.land().position()?;
                    if (pos.y - press_y).abs() < SHIFT_DRAG_PX * self.scale {
                        return Some(canvas::Action::capture());
                    }
                    // The pointer moved: this is a fine drag, starting at
                    // the value under the press.
                    state.pending_shift = None;
                    state.last_click = Some(Instant::now());
                    state.dragging = true;
                    state.last_drag_move = Some(Instant::now());
                    state.drag_pos = Some(pos.y);
                    state.drag_t = Some(vol_to_t(press_value));
                    return Some(
                        canvas::Action::publish((self.on_press)(press_value, None))
                            .and_capture(),
                    );
                }
                if !state.dragging {
                    let hover = over_track(cursor);
                    if hover == state.hover {
                        return None;
                    }
                    state.hover = hover;
                    return Some(canvas::Action::request_redraw());
                }
                // A drag whose release was lost long ago: this move is
                // plain hover now, not a continuation. Clear the stale
                // drag instead of jumping from its last position.
                if lost_release(
                    state.dragging,
                    state.last_drag_move,
                    Instant::now(),
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    // The stale drag-lit cap must go and the plain
                    // hover now applies.
                    state.hover = over_track(cursor);
                    return Some(canvas::Action::request_redraw());
                }
                let pos = cursor.land().position()?;
                let prev_y = state.drag_pos.unwrap_or(pos.y);
                let screen_dt = -(pos.y - prev_y) / track_height;
                let mult = if self.modifiers.shift() {
                    FINE_SENSITIVITY
                } else {
                    1.0
                };
                let base_t = state.drag_t.unwrap_or_else(|| vol_to_t(self.value));
                let mut t = (base_t + screen_dt * mult).clamp(0.0, 1.0);
                let snap_t = (SNAP_PX * self.scale) / track_height;
                let default_t = vol_to_t(self.default_value);
                if (t - default_t).abs() < snap_t {
                    t = default_t;
                }
                state.drag_pos = Some(pos.y);
                state.drag_t = Some(t);
                state.last_drag_move = Some(Instant::now());
                Some(canvas::Action::publish((self.on_drag)(t_to_vol(t))).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                // Hover was not tracked during the drag; the pointer
                // is (almost always) still over the track, so the cap
                // falls back to the hover colour, not the rest colour.
                state.hover = over_track(cursor);
                if state.pending_double.take().is_some() {
                    // Released in place: the double-click reset.
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    return Some(canvas::Action::publish((self.on_reset)()).and_capture());
                }
                if state.pending_shift.take().is_some() {
                    // Released in place: a Shift+click, the group gesture.
                    // Clear any drag state too: a release that ends a
                    // shift-pending press must never leave the widget
                    // believing it is still dragging, which would freeze
                    // every later external update at the pressed value.
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    return self.on_select.as_ref().map(|on_select| {
                        canvas::Action::publish(on_select()).and_capture()
                    });
                }
                if !state.dragging {
                    return None;
                }
                let released = state.drag_t.map(t_to_vol).unwrap_or(self.value);
                state.dragging = false;
                state.drag_pos = None;
                state.drag_t = None;
                state.last_drag_move = None;
                Some(canvas::Action::publish((self.on_release)()).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorLeft) => {
                let was_hover = state.hover;
                state.hover = false;
                // The pointer left after going quiet: evaluate the
                // same lost-release recovery here instead of waiting
                // for a redraw that an idle window may not schedule.
                if lost_release(
                    state.dragging,
                    state.last_drag_move,
                    Instant::now(),
                    false,
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                    return Some(canvas::Action::request_redraw());
                }
                if was_hover {
                    return Some(canvas::Action::request_redraw());
                }
                None
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(pos) = cursor.position_over(bounds) else {
                    return None;
                };
                if !self.is_over_track(pos.x, bounds.x, bounds.width) {
                    return None;
                }
                // Ctrl+scroll never nudges a value here — held down, it
                // reads as "the user means something other than a fine
                // adjustment," whatever that turns out to be (OS-level
                // zoom, a future shortcut, ...), so leave it uncaptured
                // rather than move the fader underneath it.
                if self.modifiers.control() {
                    return None;
                }
                // Lines are discrete wheel detents (dy is usually ±1 per
                // click); Pixels are a continuous trackpad/high-res stream
                // (many small events per gesture) — they need very
                // different per-event magnitudes or one feels dead and the
                // other feels like it teleports. The step is in RME
                // normalised position (`WHEEL_STEP_P`), so one notch is
                // about 1.2 dB at the bottom of the throw, 0.6 dB at
                // -20 dB and 0.3 dB at and above the -6 dB knee, like
                // TotalMix. Pixels count as twentieths of a detent.
                // Shift divides the step by four.
                let notches = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 20.0,
                };
                if notches == 0.0 {
                    return None;
                }
                let now = Instant::now();
                let fresh_gesture = state
                    .last_scroll
                    .is_none_or(|t| now.duration_since(t) > SCROLL_IDLE);
                let base_p = if fresh_gesture {
                    vol_to_p(self.value)
                } else {
                    state.scroll_p.unwrap_or_else(|| vol_to_p(self.value))
                };
                let new_p = wheel_p(base_p, notches, self.modifiers.shift());
                state.scroll_p = Some(new_p);
                state.last_scroll = Some(now);
                // The widget's own range bounds the wheel too: the
                // strip FX fader's track tops out at 0 dB, so its wheel
                // does not run on to +6 dB under a drag that cannot.
                let (lo, hi) = self.range;
                let value = p_to_vol(new_p).clamp(lo.min(hi), lo.max(hi));
                // While dragging (or stuck believing so after a lost
                // release) the cap is drawn from drag_t: keep it in
                // step with the wheel or the cap freezes in place.
                if state.dragging {
                    state.drag_t = Some(vol_to_t(value));
                    state.drag_pos = Some(pos.y);
                }
                Some(canvas::Action::publish((self.on_drag)(value)).and_capture())
            }
            // Keeps redrawing at full display refresh rate while the meter
            // and/or the cap itself are still interpolating — settles back
            // to the normal Tick-driven rate on its own once caught up
            // (see `MeterFrame`).
            canvas::Event::Window(window::Event::RedrawRequested(now)) => {
                // Recover a drag whose release was lost (focus loss
                // mid-drag): the pointer has been gone from this widget
                // for a while and no move has arrived. Without this the
                // widget believes it is still dragging and ignores every
                // external value forever, until the next click.
                if lost_release(
                    state.dragging,
                    state.last_drag_move,
                    *now,
                    cursor.position_over(bounds).is_some(),
                ) {
                    state.dragging = false;
                    state.drag_pos = None;
                    state.drag_t = None;
                    state.last_drag_move = None;
                }
                if let Some((_, _, press_at)) = state.pending_shift {
                    if press_at.elapsed() > Duration::from_millis(400) {
                        state.pending_shift = None;
                    }
                }
                if let Some((_, press_at)) = state.pending_double {
                    if press_at.elapsed() > Duration::from_millis(400) {
                        state.pending_double = None;
                    }
                }
                let mut bus_live = false;
                let mut bus_moving = false;
                if let Some((bus, slot)) = &self.bus {
                    let snapshot = bus.lock().unwrap().clone();
                    // The service stops writing visible movement once every
                    // level and held peak has fallen below the floor.  The
                    // last frame still runs: it draws the settled values and
                    // then stops scheduling.
                    bus_live = self.show_meter && snapshot.active;
                    let trim = trim_factor(self.meter_trim);
                    let (left, left_peak, left_ovr, mut right) =
                        bus_levels(&snapshot, *slot, self.meter2.is_some());
                    let left = left * trim;
                    let left_peak = left_peak * trim;
                    if let Some((value, peak, _)) = right.as_mut() {
                        *value *= trim;
                        *peak *= trim;
                    }
                    let entry = state.bus.get_or_insert_with(|| BusState {
                        left: MeterFrame::still(left),
                        right: right.map(|(v, _, _)| MeterFrame::still(v)),
                        ovr: left_ovr,
                        right_ovr: right.and_then(|(_, _, o)| o),
                    });
                    entry.ovr = left_ovr;
                    entry.right_ovr = right.and_then(|(_, _, o)| o);
                    let before = entry.left;
                    entry.left = advance_bus(
                        entry.left,
                        left,
                        left_peak,
                        snapshot.connected,
                        snapshot.ballistics,
                        *now,
                    );
                    bus_moving = paint_moved(before.value, entry.left.value)
                        || paint_moved(before.peak, entry.left.peak);
                    if let Some((value, peak, _)) = right {
                        match &mut entry.right {
                            Some(frame) => {
                                let before = *frame;
                                *frame = advance_bus(
                                    *frame,
                                    value,
                                    peak,
                                    snapshot.connected,
                                    snapshot.ballistics,
                                    *now,
                                );
                                bus_moving |= paint_moved(before.value, frame.value)
                                    || paint_moved(before.peak, frame.peak);
                            }
                            None => entry.right = Some(MeterFrame::still(value)),
                        }
                    } else {
                        entry.right = None;
                    }
                    bus_moving |= entry
                        .right
                        .is_some_and(|right| right.is_settling(*now))
                        || entry.left.is_settling(*now);
                }
                // With a bus the display comes from the shared snapshot;
                // the view-fed meter (and its interpolation) is only the
                // direct-backend fallback.
                let mut still_animating = INTERPOLATE_METERS
                    && self.show_meter
                    && self.bus.is_none()
                    && self.meter.is_settling(*now);
                let still_animating = still_animating;
                if bus_live {
                    // While the cap eases, frame at display rate so the
                    // glide is smooth and short; meters keep their rate.
                    let ms = if bus_moving {
                        METER_FRAME_MS
                    } else {
                        METER_STILL_POLL_MS
                    };
                    Some(canvas::Action::request_redraw_at(
                        *now + Duration::from_millis(ms),
                    ))
                } else if still_animating {
                    let ms = METER_FRAME_MS;
                    Some(canvas::Action::request_redraw_at(
                        *now + Duration::from_millis(ms),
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
        let (track_x, meter_x) = self.layout_x(bounds.width);
        // When the service owns metering, the canvas state carries the
        // latest bus frames; the view's own `meter` is only the fallback
        // for the direct-backend path.
        let (meter, meter2, available, meter2_available, ovr, meter2_ovr) =
            match (self.bus.as_ref(), &state.bus) {
                (Some(_), Some(bus)) => (
                    bus.left,
                    bus.right,
                    self.meter_available,
                    self.meter2_available,
                    bus.ovr,
                    bus.right_ovr,
                ),
                _ => (
                    self.meter,
                    self.meter2,
                    self.meter_available,
                    self.meter2_available,
                    None,
                    None,
                ),
            };
        let mut layers: Vec<Geometry> = Vec::with_capacity(4);

        // Static layer 0: the meter's dark well and (when unmetered) the
        // N/A dashes. Only the level changes per tick, and it is drawn with
        // plain rectangles in the dynamic layer below.
        if self.show_meter {
            let (meter_rect, _) = meter_column(meter_x, bounds.height, self.scale);
            let key = hash_of(|h| {
                (
                    bounds.width.to_bits(),
                    bounds.height.to_bits(),
                    self.scale.to_bits(),
                )
                    .hash(h);
                meter_x.to_bits().hash(h);
                (available, meter2_available, meter2.is_some()).hash(h);
            });
            if state.meter_key.replace(key) != key {
                state.meter_cache.clear();
            }
            layers.push(state.meter_cache.draw(renderer, bounds.size(), |frame| {
                draw_meter_chrome(
                    frame,
                    meter_rect,
                    self.scale,
                    self.meter_bg,
                    available,
                    meter2.map(|_| meter2_available),
                    BAR_GAP * self.scale,
                );
                draw_level_text(frame, meter_rect, self.scale);
            }));
        }

        // Dynamic layer: the level (and the label, on the cells that have
        // one). Redrawn every time.
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        if self.show_meter {
            let rms_plus_3db = self
                .bus
                .as_ref()
                .map(|(bus, _)| bus.lock().unwrap().ballistics.rms_plus_3db)
                .unwrap_or(true);
            let (meter_rect, _) = meter_column(meter_x, bounds.height, self.scale);
            draw_meter(
                &mut frame,
                meter_rect,
                meter.shown(Instant::now()),
                meter.peak,
                self.scale,
                available,
                ovr,
                meter2.map(|m| {
                    (
                        m.shown(Instant::now()),
                        m.peak,
                        meter2_available,
                        meter2_ovr,
                    )
                }),
                BAR_GAP * self.scale,
                rms_plus_3db,
            );
        }
        if let Some(label) = &self.label {
            frame.fill_text(canvas::Text {
                content: label.clone(),
                position: Point::new(bounds.width / 2.0, bounds.height / 2.0),
                color: self.label_color,
                size: (theme::TEXT_MICRO * self.scale).into(),
                align_x: advanced_text::Alignment::Center,
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }
        layers.push(frame.into_geometry());

        // Static layer 1: the rail and its cap, which only move with the
        // value.
        if self.show_track {
            // The cap is drawn at the current value directly, like the
            // reference client's fader: external absolute values take
            // effect on the next frame, with no easing trail. While
            // dragging, the local drag target stands in for the value.
            let display_value = if state.dragging {
                state.drag_t.map(t_to_vol).unwrap_or(self.value)
            } else {
                self.value
            };
            let marks_left = meter_x + METER_W * self.scale;
            let key = hash_of(|h| {
                (
                    bounds.width.to_bits(),
                    bounds.height.to_bits(),
                    self.scale.to_bits(),
                )
                    .hash(h);
                (display_value.to_bits(), self.default_value.to_bits()).hash(h);
                (self.range.0.to_bits(), self.range.1.to_bits()).hash(h);
                (state.dragging, state.hover, track_x.to_bits(), marks_left.to_bits())
                    .hash(h);
                // The cap carries the group colour, so a change must
                // invalidate the cached rail layer.
                self.cap_tint
                    .map(|c| [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()])
                    .hash(h);
                // The level fill colour likewise (FX faders gray out
                // while their effect is off).
                [
                    self.fill.r.to_bits(),
                    self.fill.g.to_bits(),
                    self.fill.b.to_bits(),
                    self.fill.a.to_bits(),
                ]
                .hash(h);
            });
            if state.track_key.replace(key) != key {
                state.track_cache.clear();
            }
            layers.push(state.track_cache.draw(renderer, bounds.size(), |frame| {
                let track_top = if self.show_meter {
                    meter_top_reserve(self.scale)
                } else {
                    0.0
                } + self.top_inset;
                draw_track(
                    frame,
                    Rectangle::new(
                        Point::new(track_x, track_top),
                        Size::new(TRACK_W * self.scale, bounds.height - track_top),
                    ),
                    display_value,
                    self.default_value,
                    self.range,
                    state.dragging,
                    state.hover,
                    self.scale,
                    self.fill,
                    self.show_meter,
                    self.slot_w,
                    marks_left,
                    self.cap_tint,
                );
            }));
        }
        layers
    }

    fn mouse_interaction(
        &self,
        _state: &State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        // No grab hand: over a strip of faders it covers the very thing the
        // user is reading (levels, scale, the cap), so the default cursor
        // stays.
        mouse::Interaction::None
    }
}

/// Splits the meter/ruler column starting at `x` into the bar itself and
/// the lane the dB numbers sit in, right of it (next to the fader track).
fn meter_column(x: f32, height: f32, scale: f32) -> (Rectangle, Rectangle) {
    // The VU element spans its complete height.  The OVR segment is drawn
    // inside the top of the same column, not above it.
    let top = meter_top_reserve(scale);
    let height = (height - top).max(0.0);
    let meter = Rectangle::new(Point::new(x, top), Size::new(METER_W * scale, height));
    (meter, meter)
}

const METER_RADIUS: f32 = 2.0;
const CLIP_H: f32 = 6.0;
/// Space between the top of the VU scale and the separate OVR LEDs.

pub(crate) fn meter_top_reserve(_scale: f32) -> f32 {
    0.0
}
/// TotalMix's peak/over meter extends 6 dB above full scale.  The +3 dB
/// mark is the red ruler tick between the 0 dB and +6 dB ends.
const METER_RED_DB: f32 = 3.0;
/// TotalMix treats a peak within 0.1 dB of full scale as an overload.
/// The one definition lives in the link payload, shared with the
/// server meter words and the TCS client.
const OVR_DB: f32 = totalcontrol_link::payload::OVR_PEAK_DB;
/// TotalMix draws its RMS bar from the sine-normalised meter word: a
/// full-scale sine reads 0 dB on the bar, and programme whose true RMS
/// is within about 3 dB of full scale enters the red section above
/// 0 dB. The bus carries true RMS linear amplitude; the bar scales it
/// by this factor (sqrt(2), +3.0103 dB) when drawing. The peak line is
/// not scaled: the peak word is true peak dB.
const SINE_NORM_LINEAR: f32 = std::f32::consts::SQRT_2;

/// The one RMS display law: a bus level (true RMS linear amplitude)
/// becomes the level every RMS display derives from — the VU bar and
/// the strips' numeric readout in RMS mode alike. With the RMS +3dB
/// setting on, TotalMix draws both from the sine-normalised RMS
/// word, so both read a full-scale sine at 0 dB; with it off, both
/// read the true RMS level. Neither display re-derives the
/// normalisation on its own. The peak display level needs no
/// conversion: it is the raw peak word.
pub(crate) fn rms_display_level(level: f32, rms_plus_3db: bool) -> f32 {
    let factor = if rms_plus_3db { SINE_NORM_LINEAR } else { 1.0 };
    (level.clamp(0.0, 2.0) * factor).clamp(0.0, 2.0)
}
/// Scale tick lines shown in the ruler column, bottom to top.  −3 dB is
/// the green tick; it has no number.  The numbered ticks are in
/// `RULER_LABEL_TICKS`.
const RULER_TICKS: [f32; 8] = [
    -60.0,
    -40.0,
    -20.0,
    -10.0,
    -6.0,
    -3.0,
    0.0,
    METER_RED_DB,
];
const RULER_LABEL_TICKS: [f32; 6] = [-60.0, -40.0, -20.0, -10.0, -6.0, 0.0];

/// Colour of one ruler tick: the +3 dB mark red, the −3 dB mark
/// green, 0 dB bright, the rest faint. Shared by the full strip's
/// ruler and the collapsed strip's level stripes.
fn ruler_tick_color(db: f32) -> Color {
    if db == METER_RED_DB {
        theme::mred()
    } else if db == -3.0 {
        theme::mgreen()
    } else if db == 0.0 {
        Color::from_rgba8(0xff, 0xff, 0xff, 0.82)
    } else {
        Color::from_rgba8(0xff, 0xff, 0xff, 0.24)
    }
}

/// `f32::clamp` panics if `lo > hi` — which a plain `min - margin, max -
/// margin` pair can produce for a single bad frame: iced 0.14 has a layout
/// quirk where a `Canvas` inside a horizontally-scrollable row can receive
/// a stale, much-too-small `bounds` for one frame right after its declared
/// `Length::Fixed` size changes (observed when a window resize changes
/// `ui_scale`, and so every strip's width, mid-session — see
/// `app::recompute_ui_scale`; the next frame recovers on its own).
/// Drawing code must never crash the whole app over a transient bad
/// layout, so every clamp against a widget's own bounds goes through this
/// instead of the raw method.
fn safe_clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if lo <= hi {
        v.clamp(lo, hi)
    } else {
        (lo + hi) / 2.0
    }
}

/// The meter's color zones, bottom to top, as (upper edge in dB, color).
/// Current TotalMix (2.x) colours the VU bar in three bands: green below
/// -3 dB, yellow from -3 dB to 0 dB, and red above 0 dB.  Its meter scale
/// keeps about 6 dB of headroom above 0, so a hot signal is visible as a
/// red segment before the separate OVR block lights.
fn meter_zones() -> [(f32, Color); 3] {
    [
        (-3.0, theme::mgreen()),
        (0.0, theme::ysim()),
        (TOP_DB, theme::mred()),
    ]
}

/// The bars are opaque; the scale labels are drawn underneath and may be
/// hidden by a raised bar, exactly like printed marks behind a moving meter.
const FILL_ALPHA: f32 = 1.0;

/// A full-width wash spanning the whole ruler column — not a slim pill
/// off to one side — precisely so `draw_ruler`'s numbers can be
/// superimposed on it rather than pushed into their own extra lane
/// (which used to widen this whole column well past what the numbers
/// alone need, shoving the fader and everything after it further right
/// than the reference: see `METER_RULER_W`'s own doc comment). Tints
/// through `meter_zones` (green, amber, red), plus a
/// separate clip "LED" above the track that lights up near 0 dBFS.
/// `available` is a per-session backend capability (see `DeviceHandle::
/// has_input_meter`/`has_playback_meters`), not a per-tick reading —
/// when `false`, the channel has no real level data on this backend
/// (e.g. playback meters on every real backend today; input meters too
/// on the ALSA/kernel-driver backend, see `PROTOCOL.md`'s "VU meters:
/// conclusion"). Rendering that as a normal meter pinned at 0 would read
/// as "silence", which is a different claim than "not measured" — so
/// this draws a dashed, uncolored track instead of pretending there's a
/// live reading.
/// Dispatches to one full-width bar, or — when `right` is `Some` — two
/// thin bars side by side sharing `r` (same height as a single bar,
/// half the width each, a small gap between): a linked stereo pair's
/// meter in real TotalMix isn't one wide bar, it's the two mono meters
/// placed edge to edge (user-confirmed against the reference, having
/// caught this session's own earlier gap where a linked pair silently
/// only ever showed its left/even channel's level).
/// Splits the meter column into one bar, or two bars for a linked
/// stereo pair. An individual bar's width is the full strip's: a mono
/// bar is `METER_W * MONO_BAR_RATIO` wide wherever the column is,
/// and a stereo pair's bars share the column minus `gap_w`. The
/// caller supplies the gap (`BAR_GAP` in both the full and the
/// collapsed strip).
fn meter_split(
    r: Rectangle,
    scale: f32,
    second: bool,
    gap_w: f32,
) -> (Rectangle, Option<Rectangle>) {
    // A mono bar is centred and just covers the level text; a linked pair
    // uses the full VU width split into two bars with a small gap.
    if !second {
        let width = (METER_W * MONO_BAR_RATIO * scale).min(r.width);
        let left = Rectangle::new(
            Point::new(r.x + (r.width - width) / 2.0, r.y),
            Size::new(width, r.height),
        );
        return (left, None);
    }
    let gap = gap_w;
    let half_w = ((r.width - gap) / 2.0).max(0.0);
    let left = Rectangle::new(r.position(), Size::new(half_w, r.height));
    (
        left,
        Some(Rectangle::new(
            Point::new(r.x + half_w + gap, r.y),
            Size::new(half_w, r.height),
        )),
    )
}

/// The static part of a meter: its dark well and, on a backend without a
/// meter for this channel, the N/A dashes.  Cached per fader; the moving
/// level and peak are drawn with plain rectangles on the dynamic layer.
fn draw_meter_chrome(
    frame: &mut Frame,
    r: Rectangle,
    scale: f32,
    meter_bg: Color,
    available: bool,
    second_available: Option<bool>,
    bar_gap: f32,
) {
    let (left, right) = meter_split(r, scale, second_available.is_some(), bar_gap);
    draw_meter_bar_chrome(frame, left, scale, meter_bg, available);
    if let (Some(r2), Some(available2)) = (right, second_available) {
        draw_meter_bar_chrome(frame, r2, scale, meter_bg, available2);
    }
}

fn draw_meter_bar_chrome(
    frame: &mut Frame,
    r: Rectangle,
    scale: f32,
    meter_bg: Color,
    available: bool,
) {
    // The VU well starts level with the fader channel; the OVR LEDs sit
    // above it inside the strip rather than extending the well upward.
    frame.fill(
        &Path::new(|b| {
            b.rounded_rectangle(r.position(), r.size(), (METER_RADIUS * scale).into())
        }),
        meter_bg,
    );
    if !available {
        let dash_w = r.width * 0.5;
        let dash_h = 2.0 * scale;
        let dash_x = r.x + (r.width - dash_w) / 2.0;
        let count = ((r.height / (dash_h * 2.5)).floor() as usize).max(1);
        for i in 0..count {
            let dash_y = r.y + r.height * (i as f32 + 0.5) / count as f32;
            frame.fill_rectangle(
                Point::new(dash_x, dash_y - dash_h / 2.0),
                Size::new(dash_w, dash_h),
                Color::from_rgb8(0x3a, 0x3a, 0x3e),
            );
        }
    }
}

/// Draws the moving part of one or two meter bars.
fn draw_meter(
    frame: &mut Frame,
    r: Rectangle,
    level: f32,
    peak: f32,
    scale: f32,
    available: bool,
    ovr: Option<bool>,
    right: Option<(f32, f32, bool, Option<bool>)>,
    bar_gap: f32,
    rms_plus_3db: bool,
) {
    let (left, right_rect) = meter_split(r, scale, right.is_some(), bar_gap);
    draw_meter_bar(frame, left, level, peak, scale, available, ovr, rms_plus_3db);
    if let (Some(r2), Some((level2, peak2, available2, ovr2))) = (right_rect, right) {
        draw_meter_bar(frame, r2, level2, peak2, scale, available2, ovr2, rms_plus_3db);
    }
}

fn draw_meter_bar(
    frame: &mut Frame,
    r: Rectangle,
    level: f32,
    peak: f32,
    scale: f32,
    available: bool,
    ovr: Option<bool>,
    rms_plus_3db: bool,
) {
    if !available {
        // The dark well and the N/A dashes are static and come from
        // `draw_meter_chrome`.
        return;
    }
    let l = rms_display_level(level, rms_plus_3db);
    let fill_w = r.width;
    let clip_h = CLIP_H * scale;

    // The fill is measured against the *full* `r`, exactly like
    // `draw_ruler`'s ticks and the fader cap next to it — previously
    // this track was inset by the clip-LED's reserved strip, so a
    // signal's fill top landed a few px below its own ruler gridline at
    // every dB value, worst right at 0 dBFS. The clip LED is drawn last
    // (see below) and fully opaque, so it still reads as a distinct
    // control sitting on top of the meter, not blended into it — it
    // just no longer reserves its own dead strip that the fill could
    // never reach.
    if l > 0.0 {
        // `l` is linear amplitude (1.0 = 0 dBFS), but the ruler's
        // ticks — and the fader track right next to this column — are
        // positioned on the *tapered* dB curve (`db_to_t`/`vol_to_t`),
        // not linearly. Filling by raw `l` used to land a -6 dBFS
        // signal's fill top well below the "-6" gridline instead of
        // right at it (checked: `vol_to_t(0.5)` ≈ 0.63, not 0.5) — real
        // signal data only started flowing through here this session
        // (previously every real backend read "N/A"), which is what
        // made this actually matter rather than being a latent bug.
        // Fixed color zones, console-style, instead of tinting the whole
        // bar by its peak: with an opaque fill, a hot signal used to turn
        // the entire column red, so "loud" and "clipping" looked alike.
        // Each zone is filled only as far as the level reaches into it.
        let top = r.y + r.height - r.height * vol_to_t(l);
        let mut lower_db = FLOOR_DB;
        for (upper_db, color) in meter_zones() {
            let zone_bottom = r.y + r.height - r.height * db_to_t(lower_db);
            let zone_top = (r.y + r.height - r.height * db_to_t(upper_db)).max(top);
            if zone_top < zone_bottom {
                frame.fill_rectangle(
                    Point::new(r.x, zone_top),
                    Size::new(fill_w, zone_bottom - zone_top),
                    Color {
                        a: FILL_ALPHA,
                        ..color
                    },
                );
            }
            lower_db = upper_db;
        }
    }

    // Peak-hold marker: a thin yellow line above the bar, held for the
    // configured time by `MeterAnim`.  It is independent of the bar's
    // fall, so a transient remains readable after the bar drops.
    //
    // TotalMix draws this line with zero attack and keeps it visible for
    // any level on the scale.  Compare the two levels on the *display*
    // curve, not in linear amplitude: a fixed linear gap hides quiet
    // peaks (a 48 V transient on AN2 peaks around -57 dBFS, where the gap
    // to the RMS bar is only ~0.0008 in amplitude but several pixels on
    // the ruler).
    let p = peak.clamp(0.0, 2.0);
    let peak_t = vol_to_t(p);
    let level_t = vol_to_t(l);
    let min_gap = 1.0 / r.height.max(1.0);
    if p > 0.0 && peak_t > level_t + min_gap {
        let peak_y = r.y + r.height - r.height * peak_t;
        // A 2.5 px marker is still a line, but stays visible against the
        // opaque fill and the ruler marks at the default UI scale.
        let h = (2.5 * scale).max(1.0);
        frame.fill_rectangle(
            Point::new(r.x, (peak_y - h / 2.0).max(r.y)),
            Size::new(fill_w, h),
            Color {
                a: 0.95,
                ..meter_zone_color(p)
            },
        );
    }

    // OVR LEDs sit inside the very top of the VU channel, dim until
    // triggered.  TotalMix lights them from -0.1 dBFS, so the red headroom
    // can still show the exact overshoot while the LEDs warn.
    let clip_y = r.y;
    let clip_rect = Rectangle::new(Point::new(r.x, clip_y), Size::new(fill_w, clip_h));
    let clipping = ovr.unwrap_or_else(|| is_overload(p));
    let clip_color = if clipping {
        Color {
            a: FILL_ALPHA,
            ..theme::mred()
        }
    } else {
        Color::from_rgb8(0x3a, 0x16, 0x16)
    };
    if clipping {
        let glow = Rectangle::new(
            Point::new(r.x - 2.0 * scale, clip_y - 2.0 * scale),
            Size::new(fill_w + 4.0 * scale, clip_h + 4.0 * scale),
        );
        frame.fill(
            &Path::new(|b| {
                b.rounded_rectangle(
                    glow.position(),
                    glow.size(),
                    (clip_h / 2.0 + 2.0 * scale).into(),
                )
            }),
            Color {
                a: 0.35,
                ..theme::mred()
            },
        );
    }
    frame.fill_rectangle(clip_rect.position(), clip_rect.size(), clip_color);
}

/// The narrow recessed channel a compact (no-meter) fader slides in — one
/// dark strip, not a wide slot.
const SLOT_W: f32 = 7.0;
pub(crate) const CAP_W: f32 = 22.0;
pub(crate) const CAP_H: f32 = 15.0;
const CAP_RADIUS: f32 = 3.0;
/// The FX fader draws its slot and cap at this fraction of the channel
/// fader's scale.  The channel fader uses only the same slot width, not a
/// smaller cap or track.
pub(crate) const FX_FADER_SCALE: f32 = 0.62;
pub(crate) const FX_SLOT_W: f32 = SLOT_W;
pub(crate) const CHANNEL_SLOT_W: f32 = SLOT_W * FX_FADER_SCALE;
/// Right-side length of the 0 dB reference mark, beyond the fader track.
const REF_RIGHT_W: f32 = 5.0;

fn track_value_y(r: Rectangle, value: f32, range: (f32, f32)) -> f32 {
    let (lo, hi) = range;
    let (t_lo, t_hi) = (vol_to_t(lo), vol_to_t(hi));
    let t = if t_hi > t_lo {
        ((vol_to_t(value) - t_lo) / (t_hi - t_lo)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    r.y + r.height - r.height * t
}

fn draw_track(
    frame: &mut Frame,
    r: Rectangle,
    value: f32,
    default_value: f32,
    range: (f32, f32),
    dragging: bool,
    hover: bool,
    scale: f32,
    fill_color: Color,
    show_scale: bool,
    slot_w: f32,
    marks_left: f32,
    cap_tint: Option<Color>,
) {
    // A fader with no scale is a thin secondary fader (the strip FX
    // fader, the FX panel's volume sliders): its coloured fill takes
    // the one shared muted form, so every thin fader mutes the same
    // way. The main channel fader's fill is already the quiet
    // card-stepped gray of `theme::fader_fill`.
    let fill_color = if show_scale {
        fill_color
    } else {
        theme::muted_fader_fill(fill_color)
    };
    // One line per fader: the slot *is* the rail, for the main fader and the
    // thin FX fader alike. There is no second, thinner rail inside it.
    let rail_w = slot_w * scale;
    let cap_w = CAP_W * scale;
    let cap_h = CAP_H * scale;
    let cap_radius = CAP_RADIUS * scale;

    let pos_of = |v: f32| -> f32 { track_value_y(r, v, range) };

    let cx = r.x + r.width / 2.0;
    let half_cap = cap_h / 2.0;
    let raw_y = pos_of(value);
    let cap_y = safe_clamp(raw_y, r.y + half_cap, r.y + r.height - half_cap);

    // Every fader slides in the same narrow dark strip, so the slot reads
    // above the cap — the main fader and the thin FX fader look like the
    // same piece of hardware at two sizes.
    let slot = Path::rectangle(
        Point::new(cx - (slot_w * scale) / 2.0, r.y),
        Size::new(slot_w * scale, r.height),
    );
    frame.fill(&slot, theme::fader_slot());

    // Filled portion of the rail, from the bottom up to the cap.
    if raw_y < r.y + r.height {
        let fill = Path::rectangle(
            Point::new(cx - rail_w / 2.0, cap_y),
            Size::new(rail_w, r.y + r.height - cap_y),
        );
        frame.fill(&fill, fill_color);
    }

    // Extend the ruler graduations a little under the fader cap, like the
    // printed scale on a real console.  They stay gray so the red +3 and
    // green -3 marks remain ruler-only; the cap is painted over them.
    if show_scale {
        let line_h = (1.0 * scale).max(1.0);
        let under = (5.0 * scale).max(2.0);
        // Keep the right end anchored under the cap and shorten the mark
        // to 60% of the VU-to-cap span, so it stays clear of the VU text.
        let full_w = (r.x + under - marks_left).max(1.0 * scale);
        let mark_w = full_w * 0.60;
        for db in RULER_TICKS {
            let value = 10f32.powf(db / 20.0);
            let y = track_value_y(r, value, range);
            let color = ruler_tick_color(db);
            // The +3 and -3 marks are half length and right-aligned; all
            // other graduations keep the full length.
            let w = if db == METER_RED_DB || db == -3.0 {
                mark_w * 0.5
            } else {
                mark_w
            };
            frame.fill_rectangle(
                Point::new(r.x + under - w, y - line_h / 2.0),
                Size::new(w, line_h),
                color,
            );
        }
    }

    // The fader's own centre line is the alignment mark; it is drawn as
    // part of the cap below.  Keep a fixed 0 dB reference tick on the right
    // side of the channel as well, matching the ruler's 0 dB tick.  The FX
    // fader has no marks at all, so this is gated by `show_scale`.
    if show_scale {
        let ref_y = safe_clamp(pos_of(default_value), r.y, r.y + r.height);
        let guide_h = (1.0 * scale).max(1.0);
        // Repeat the brighter 0 dB line just outside the fader slot's right
        // edge, still inside the track.
        let right_x = cx + (slot_w * scale) / 2.0 + (1.0 * scale).max(1.0);
        frame.fill_rectangle(
            Point::new(right_x, ref_y - guide_h / 2.0),
            Size::new((REF_RIGHT_W * scale).max(2.0), guide_h),
            Color {
                a: 0.85,
                ..theme::text_primary()
            },
        );
    }

    // Cap — flat + ridged, like a real fader cap grip, no heavy bevel.
    let cap_left = cx - cap_w / 2.0;
    let cap_top = cap_y - half_cap;

    let body = Path::new(|b| {
        b.rounded_rectangle(
            Point::new(cap_left, cap_top),
            Size::new(cap_w, cap_h),
            cap_radius.into(),
        )
    });
    // A group-tinted cap keeps its colour while dragging; only the
    // plain cap flashes white under the pointer. A thin fader's plain
    // cap rests in the secondary text gray instead of the main
    // fader's light silver — muted, and still readable on both the
    // normal and the active channel surface. Hover (no drag) brightens
    // the cap slightly for every variant — main, thin and tinted alike
    // — well below the drag-lit colour, as on a knob.
    const HOVER_LIGHTEN: f32 = 0.15;
    let base_color = match cap_tint {
        Some(tint) => tint,
        None if dragging && show_scale => Color::from_rgb8(0xf0, 0xf1, 0xf4),
        None if dragging => theme::blend(theme::text_sec(), theme::text_primary(), 0.45),
        None if show_scale => theme::FADER,
        None => theme::text_sec(),
    };
    let body_color = if hover && !dragging {
        theme::blend(base_color, Color::WHITE, HOVER_LIGHTEN)
    } else {
        base_color
    };
    frame.fill(&body, body_color);

    // Ridge lines — grip texture. The middle one doubles as a precise
    // position marker (thin bright line, like the reference line on some
    // analog console fader caps) rather than a fourth separate line drawn
    // on top of it at the same y.
    if show_scale {
        for i in 1..=3 {
            let y = cap_top + (cap_h / 4.0) * i as f32;
            let (x, w, h) = if i == 2 {
                // Centre line: twice the thickness, full cap width.
                (cap_left, cap_w, (2.0 * scale).max(2.0))
            } else {
                (
                    cap_left + 3.0 * scale,
                    cap_w - 6.0 * scale,
                    (1.0 * scale).max(1.0),
                )
            };
            let ridge = Path::rectangle(Point::new(x, y - h / 2.0), Size::new(w, h));
            let color = if i == 2 {
                Color::from_rgb8(0x4a, 0x4c, 0x52)
            } else {
                Color::from_rgba8(0x00, 0x00, 0x00, 0.25)
            };
            frame.fill(&ridge, color);
        }
    }

    frame.stroke(
        &body,
        Stroke::default().with_color(theme::border()).with_width(1.0),
    );
}

/// The VU level text, centred inside the meter column.  It is drawn before
/// the dynamic level bar, so the bar covers it as it rises.  There are no
/// tick marks inside the VU element.
fn draw_level_text(frame: &mut Frame, r: Rectangle, scale: f32) {
    for db in RULER_LABEL_TICKS {
        let y = safe_clamp(
            meter_y(r, db),
            r.y + 4.0 * scale,
            r.y + r.height - 4.0 * scale,
        );
        let label = if db == 0.0 {
            "0".to_string()
        } else {
            format!("{}", -db as i32)
        };
        frame.fill_text(canvas::Text {
            content: label,
            position: Point::new(r.x + r.width / 2.0, y),
            color: theme::VU_LABEL,
            size: (theme::TEXT_MICRO * scale).into(),
            align_x: advanced_text::Alignment::Center,
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });
    }
}

/// Horizontal extents of the collapsed meter's level stripes.
/// Every stripe has the same length (`COLLAPSED_STRIPE_LEN`) on a
/// mono channel and on a linked pair, and starts
/// `COLLAPSED_STRIPE_GAP` out from its bar's outer edge. A stripe
/// never crosses the canvas edge (the limit of the painted
/// content, the card's side inset — the guard — staying open).
/// `r` is the centred meter column inside a canvas `canvas_w`
/// wide; the returned rectangles carry `r`'s y and height with
/// the stripe x-extents.
fn level_stripe_spans(
    r: Rectangle,
    canvas_w: f32,
    scale: f32,
    second: bool,
    bar_gap: f32,
) -> (Rectangle, Rectangle) {
    let (left_bar, right_bar) = meter_split(r, scale, second, bar_gap);
    let right_edge = right_bar
        .as_ref()
        .map_or(left_bar.x + left_bar.width, |b| b.x + b.width);
    let gap = COLLAPSED_STRIPE_GAP * scale;
    let len = COLLAPSED_STRIPE_LEN * scale;
    let left_len = len.min((left_bar.x - gap).max(0.0));
    let right_len = len.min((canvas_w - right_edge - gap).max(0.0));
    let left = Rectangle::new(
        Point::new(left_bar.x - gap - left_len, r.y),
        Size::new(left_len, r.height),
    );
    let right = Rectangle::new(
        Point::new(right_edge + gap, r.y),
        Size::new(right_len, r.height),
    );
    (left, right)
}

/// The collapsed strip's level stripes: one tick per ruler level on
/// each outer side of the VU bars, starting a little out from
/// each bar's outer edge (see `level_stripe_spans`). Tick
/// colours and heights match the full strip's ruler; y positions
/// come from the meter scale itself.
fn draw_level_stripes(
    frame: &mut Frame,
    r: Rectangle,
    canvas_w: f32,
    scale: f32,
    second: bool,
    bar_gap: f32,
) {
    let (left, right) = level_stripe_spans(r, canvas_w, scale, second, bar_gap);
    let line_h = (1.0 * scale).max(1.0);
    for db in RULER_TICKS {
        let y = meter_y(r, db);
        let color = ruler_tick_color(db);
        frame.fill_rectangle(
            Point::new(left.x, y - line_h / 2.0),
            Size::new(left.width, line_h),
            color,
        );
        frame.fill_rectangle(
            Point::new(right.x, y - line_h / 2.0),
            Size::new(right.width, line_h),
            color,
        );
    }
}

pub fn fader<'a, Message: 'a>(fader: Fader<Message>) -> Element<'a, Message>
where
    Message: Clone,
{
    let height = fader.height;
    // With a meter, this is the main strip fader: `Fill` so the canvas
    // spans the strip's actual content width, and `Fader::track_x` centers
    // the track within whatever width that turns out to be. Without one,
    // it's a Matrix-view cell — small and `Fixed`, as before; `Fill` there
    // would blow up inside the Matrix's horizontally-scrollable row, which
    // has no bound on how wide a `Fill` child could claim.
    let width = if fader.show_meter {
        Length::Fill
    } else {
        Length::Fixed(fader.compact_width * fader.scale)
    };
    Canvas::new(fader)
        .width(width)
        .height(Length::Fixed(height))
        .into()
}

/// The meter+ruler column on its own, with no track/cap and no mouse
/// interaction at all — for a collapsed strip, which trades every control
/// (fader, mute/solo, pan) for a glance-only level readout.
struct VuMeter {
    level: MeterFrame,
    meter2: Option<MeterFrame>,
    meter2_available: bool,
    scale: f32,
    available: bool,
    bus: Option<(Arc<Mutex<MeterSnapshot>>, BusSlot)>,
    meter_trim: f32,
    meter_bg: Color,
}

impl<Message> canvas::Program<Message> for VuMeter {
    type State = Option<BusState>;

    fn update(
        &self,
        state: &mut Option<BusState>,
        event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        // See `Fader`'s identical arm.
        match event {
            canvas::Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some((bus, slot)) = &self.bus {
                    let snapshot = bus.lock().unwrap().clone();
                    let active = snapshot.active;
                    let trim = trim_factor(self.meter_trim);
                    // Both bars advance from the bus exactly as on the
                    // full strip's fader: a linked pair's right level,
                    // held peak and overload come from the next bus
                    // slot, never from the view-fed fallback frame.
                    let (left, peak, ovr, mut right) =
                        bus_levels(&snapshot, *slot, self.meter2.is_some());
                    let left = left * trim;
                    let peak = peak * trim;
                    if let Some((value, rpeak, _)) = right.as_mut() {
                        *value *= trim;
                        *rpeak *= trim;
                    }
                    let right_ovr = right.and_then(|(_, _, o)| o);
                    let entry = state.get_or_insert_with(|| BusState {
                        left: MeterFrame::still(left),
                        right: right.map(|(v, _, _)| MeterFrame::still(v)),
                        ovr,
                        right_ovr,
                    });
                    entry.ovr = ovr;
                    entry.right_ovr = right_ovr;
                    let before = entry.left;
                    entry.left = advance_bus(
                        entry.left,
                        left,
                        peak,
                        snapshot.connected,
                        snapshot.ballistics,
                        *now,
                    );
                    let mut moving = paint_moved(before.value, entry.left.value)
                        || paint_moved(before.peak, entry.left.peak)
                        || entry.left.is_settling(*now);
                    if let Some((value, rpeak, _)) = right {
                        match &mut entry.right {
                            Some(frame) => {
                                let rbefore = *frame;
                                *frame = advance_bus(
                                    *frame,
                                    value,
                                    rpeak,
                                    snapshot.connected,
                                    snapshot.ballistics,
                                    *now,
                                );
                                moving |= paint_moved(rbefore.value, frame.value)
                                    || paint_moved(rbefore.peak, frame.peak)
                                    || frame.is_settling(*now);
                            }
                            None => entry.right = Some(MeterFrame::still(value)),
                        }
                    } else {
                        entry.right = None;
                    }
                    return active.then(|| {
                        let ms = if moving {
                            METER_FRAME_MS
                        } else {
                            METER_STILL_POLL_MS
                        };
                        canvas::Action::request_redraw_at(
                            *now + Duration::from_millis(ms),
                        )
                    });
                }
                (INTERPOLATE_METERS && self.level.is_settling(*now))
                    .then_some(canvas::Action::request_redraw_at(
                        *now + Duration::from_millis(METER_FRAME_MS),
                    ))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Option<BusState>,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        // The canvas spans the collapsed content width. The meter
        // reuses the full strip's stereo VU column, centred in
        // the channel, leaving room on both outer sides for the
        // level stripes.
        let top = meter_top_reserve(self.scale);
        let column_w = (METER_W * self.scale).min(bounds.width);
        let meter_rect = Rectangle::new(
            Point::new(((bounds.width - column_w) / 2.0).max(0.0), top),
            Size::new(column_w, (bounds.height - top).max(0.0)),
        );
        // With a bus, both bars draw the frames the update advanced
        // from it (the right bar included); the view-fed frames are
        // only the direct-backend fallback, as on the full strip.
        let (level, right_frame, right_ovr) = if self.bus.is_some() {
            match state.as_ref() {
                Some(s) => (s.left, s.right, s.right_ovr),
                None => (self.level, self.meter2, None),
            }
        } else {
            (self.level, self.meter2, None)
        };
        let (top, peak) = (level.shown(Instant::now()), level.peak);
        let available = self.available || self.bus.is_some();
        let ovr = state.as_ref().and_then(|s| s.ovr);
        draw_meter_chrome(
            &mut frame,
            meter_rect,
            self.scale,
            self.meter_bg,
            available,
            right_frame.map(|_| self.meter2_available),
            BAR_GAP * self.scale,
        );
        draw_level_stripes(
            &mut frame,
            meter_rect,
            bounds.width,
            self.scale,
            right_frame.is_some(),
            BAR_GAP * self.scale,
        );
        draw_level_text(&mut frame, meter_rect, self.scale);
        let rms_plus_3db = self
            .bus
            .as_ref()
            .map(|(bus, _)| bus.lock().unwrap().ballistics.rms_plus_3db)
            .unwrap_or(true);
        draw_meter(
            &mut frame,
            meter_rect,
            top,
            peak,
            self.scale,
            available,
            ovr,
            right_frame.map(|m| {
                (
                    m.shown(Instant::now()),
                    m.peak,
                    self.meter2_available,
                    right_ovr,
                )
            }),
            BAR_GAP * self.scale,
            rms_plus_3db,
        );
        vec![frame.into_geometry()]
    }
}

#[allow(clippy::too_many_arguments)]
pub fn vu_meter<'a, Message: 'a>(
    level: MeterFrame,
    meter2: Option<MeterFrame>,
    meter2_available: bool,
    height: f32,
    scale: f32,
    available: bool,
    bus: Option<(Arc<Mutex<MeterSnapshot>>, BusSlot)>,
    meter_trim: f32,
    meter_bg: Color,
) -> Element<'a, Message> {
    Canvas::new(VuMeter {
        level,
        meter2,
        meter2_available,
        scale,
        available,
        bus,
        meter_trim,
        meter_bg,
    })
    // Fill: the canvas spans the collapsed content width so the
    // level stripes can run from the bars to the content edges;
    // the meter column itself is centred inside (see
    // `VuMeter::draw`).
    .width(Length::Fill)
    .height(Length::Fixed(height))
    .into()
}


/// The FX bus meter: the send (`In`) and return (`Out`) bars drawn
/// exactly like a collapsed channel's stereo VU — the full strip's
/// stereo VU column centred in the canvas, level stripes outside
/// the bars, and the same canvas height as a channel meter, so
/// every meter in the GUI shares one scale.  It reads the
/// device-service bus from its own canvas so the FX column stays
/// live at the slow housekeeping tick; without a bus it draws the
/// view-fed anim values captured at build.
pub struct FxMeter {
    bus: Option<Arc<Mutex<MeterSnapshot>>>,
    fallback: Option<([f32; 2], [f32; 2], [bool; 2])>,
    height: f32,
    scale: f32,
}

/// Peak-hold state for the FX meter canvas (the bus snapshot carries
/// levels and overload only, so the hold line lives here).  Cells,
/// because the canvas draws with a shared state reference.
pub struct FxMeterState {
    peak: [std::cell::Cell<f32>; 2],
    peak_at: [std::cell::Cell<Option<Instant>>; 2],
}

impl Default for FxMeterState {
    fn default() -> Self {
        Self {
            peak: [std::cell::Cell::new(0.0), std::cell::Cell::new(0.0)],
            peak_at: [std::cell::Cell::new(None), std::cell::Cell::new(None)],
        }
    }
}

/// How long a peak stays held before it falls back to the level.
const FX_PEAK_HOLD: Duration = Duration::from_millis(1200);

impl<Message> canvas::Program<Message> for FxMeter {
    type State = FxMeterState;

    fn update(
        &self,
        _state: &mut FxMeterState,
        event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            canvas::Event::Window(window::Event::RedrawRequested(now)) if self.bus.is_some() => {
                let active = self
                    .bus
                    .as_ref()
                    .is_some_and(|bus| bus.lock().unwrap().active);
                active.then(|| {
                    canvas::Action::request_redraw_at(*now + Duration::from_millis(METER_FRAME_MS))
                })
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &FxMeterState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (levels, hint_peaks, overloads) = match &self.bus {
            Some(bus) => {
                let snapshot = bus.lock().unwrap().clone();
                (snapshot.fx, snapshot.fx, snapshot.fx_overload)
            }
            None => self
                .fallback
                .unwrap_or(([0.0, 0.0], [0.0, 0.0], [false, false])),
        };
        let now = Instant::now();
        let scale = self.scale;
        // In and Out are the two bars of the standard stereo VU
        // column, centred in the canvas exactly as on a collapsed
        // channel, with the level stripes outside them.
        let top = meter_top_reserve(scale);
        let column_w = (METER_W * scale).min(bounds.width);
        let meter_rect = Rectangle::new(
            Point::new(((bounds.width - column_w) / 2.0).max(0.0), top),
            Size::new(column_w, (bounds.height - top).max(0.0)),
        );
        let (in_rect, out_rect) = meter_split(meter_rect, scale, true, BAR_GAP * scale);
        let out_rect = out_rect.expect("a stereo meter has a right bar");
        let rms_plus_3db = self
            .bus
            .as_ref()
            .map(|bus| bus.lock().unwrap().ballistics.rms_plus_3db)
            .unwrap_or(true);
        for (rect, i) in [(in_rect, 0usize), (out_rect, 1usize)] {
            draw_meter_bar_chrome(
                &mut frame,
                rect,
                scale,
                theme::METER_WELL_ACTIVE,
                true,
            );
            if levels[i] >= state.peak[i].get() {
                state.peak[i].set(levels[i]);
                state.peak_at[i].set(Some(now));
            } else if state
                .peak_at[i]
                .get()
                .is_some_and(|t| now.duration_since(t) >= FX_PEAK_HOLD)
            {
                state.peak[i].set(levels[i]);
                state.peak_at[i].set(Some(now));
            }
            let peak = state.peak[i].get().max(hint_peaks[i]);
            draw_meter_bar(
                &mut frame,
                rect,
                levels[i],
                peak,
                scale,
                true,
                Some(overloads[i]),
                rms_plus_3db,
            );
        }
        draw_level_stripes(
            &mut frame,
            meter_rect,
            bounds.width,
            scale,
            true,
            BAR_GAP * scale,
        );
        draw_level_text(&mut frame, meter_rect, scale);
        let _ = self.height;
        vec![frame.into_geometry()]
    }
}

/// The FX meter column's canvas: the centred stereo VU column
/// with its outside stripes, at the fixed total width the layout
/// below captions.
pub const FX_METER_W: f32 = 54.0;

pub fn fx_meter<'a, Message: 'a>(
    bus: Option<Arc<Mutex<MeterSnapshot>>>,
    fallback: Option<([f32; 2], [f32; 2], [bool; 2])>,
    height: f32,
    scale: f32,
) -> Element<'a, Message> {
    Canvas::new(FxMeter {
        bus,
        fallback,
        height,
        scale,
    })
    .width(Length::Fixed(FX_METER_W * scale))
    .height(Length::Fixed(height))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_position_within_0_06_db_of_unity_snaps_to_unity() {
        // A position whose converted level is within 0.06 dB of 0 dB
        // publishes exactly unity, on both sides of centre.  The snap
        // boundary itself (exactly 0.06 dB) is kept.
        for db in [-0.05_f32, 0.05, 0.0] {
            let vol = t_to_vol(db_to_t(db));
            assert_eq!(vol, 1.0, "{db} dB must snap to unity, got {vol}");
        }
        let kept = t_to_vol(db_to_t(0.06));
        assert!(
            (kept - 10f32.powf(0.06 / 20.0)).abs() < 1e-4,
            "exactly 0.06 dB is kept, got {kept}"
        );
        assert_ne!(kept, 1.0);
    }

    #[test]
    fn paint_moved_ignores_changes_the_eye_cannot_see() {
        // A held peak or a steady tone moves by a small fraction of a dB
        // per frame.  Such a change must not schedule another whole-window
        // present, or a static meter keeps the compositor busy forever.
        let level = 10f32.powf(-40.0 / 20.0);
        let tiny = 10f32.powf(-40.01 / 20.0);
        assert!(
            !paint_moved(level, tiny),
            "0.01 dB at -40 dBFS cannot move the bar a pixel"
        );
        assert!(paint_moved(level, f32::EPSILON), "silence must move it");
        let loud = 10f32.powf(-30.0 / 20.0);
        assert!(paint_moved(level, loud), "10 dB must move the bar");
    }

    #[test]
    fn meter_fill_curve_is_tapered_not_linear() {
        // Guards `draw_meter`'s fill-height fix: a -6 dBFS signal
        // (linear amplitude 0.5) must land its fill top at the
        // ruler's own tapered "-6" position, not halfway up the
        // column — the bug this fixed used raw linear amplitude
        // directly as the fill fraction, which would make this
        // assertion fail (0.5 vs 0.5, no taper).
        let t = vol_to_t(0.5);
        assert!(
            (t - 0.5).abs() > 0.1,
            "expected the tapered curve to differ meaningfully from linear 0.5, got {t}"
        );
        // And it should match `db_to_t` fed the actual dB value,
        // since that's what the ruler's own ticks use — the whole
        // point is these two agree.
        let expected = db_to_t(20.0 * 0.5f32.log10());
        assert!((t - expected).abs() < 1e-4);
    }

    #[test]
    fn a_quiet_peak_line_stays_visible_on_the_tapered_scale() {
        // AN2's 48 V switching transient measured about -57 dBFS peak
        // against -64 dB RMS.  The old linear-gap test (`peak > level +
        // 0.002`) hid it; comparing the tapered display positions keeps
        // the yellow line visible.
        let level = 10f32.powf(-64.0 / 20.0);
        let peak = 10f32.powf(-57.0 / 20.0);
        let height = 350.0;
        assert!(
            peak <= level + 0.002,
            "the old linear-gap test must hide this quiet peak"
        );
        assert!(
            vol_to_t(peak) > vol_to_t(level) + 1.0 / height,
            "the tapered display curve must keep at least one pixel between the bar and the peak line"
        );
    }

    #[test]
    fn a_lost_release_is_detected_only_when_stale_and_outside() {
        let now = Instant::now();
        // Dragging, last input long ago, cursor gone: release was lost.
        assert!(super::lost_release(
            true,
            Some(now - Duration::from_millis(500)),
            now,
            false
        ));
        // Recent input: a live drag.
        assert!(!super::lost_release(
            true,
            Some(now - Duration::from_millis(50)),
            now,
            false
        ));
        // Cursor still over the widget: not lost, however old the move.
        assert!(!super::lost_release(
            true,
            Some(now - Duration::from_secs(5)),
            now,
            true
        ));
        // Not dragging: nothing to recover.
        assert!(!super::lost_release(
            false,
            Some(now - Duration::from_secs(5)),
            now,
            false
        ));
        assert!(!super::lost_release(true, None, now, false));
    }

    #[test]
    fn an_idle_meter_bus_stops_scheduling_frames() {
        // The service clears `active` once every level and held peak has
        // fallen below the floor.  The canvas must then stop asking for
        // frames instead of redrawing the window forever in silence.
        let bus = Arc::new(Mutex::new(MeterSnapshot::default()));
        let meter = VuMeter {
            level: MeterFrame::still(0.0),
            meter2: None,
            meter2_available: false,
            scale: 1.0,
            available: true,
            bus: Some((Arc::clone(&bus), BusSlot::Input(0))),
            meter_trim: 0.0,
            meter_bg: theme::METER_WELL,
        };
        let mut state = None;
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(20.0, 100.0));
        let now = Instant::now();
        let event = canvas::Event::Window(window::Event::RedrawRequested(now));

        let idle = canvas::Program::<()>::update(
            &meter,
            &mut state,
            &event,
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(idle.is_none(), "no frames while the bus is idle");

        bus.lock().unwrap().active = true;
        let live = canvas::Program::<()>::update(
            &meter,
            &mut state,
            &event,
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(live.is_some(), "activity schedules the next frame");
    }

    #[test]
    fn still_frame_is_never_settling() {
        // prev == value: nothing to interpolate, so no reason to keep
        // requesting redraws — this is what silence/idle looks like.
        let f = MeterFrame::still(0.3);
        assert!(!f.is_settling(f.since));
        assert!(!f.is_settling(f.since + Duration::from_millis(10)));
    }

    #[test]
    fn transitioning_frame_settles_after_the_interp_window() {
        let f = MeterFrame {
            prev: 0.2,
            value: 0.8,
            peak: 0.8,
            peak_since: Instant::now(),
            since: Instant::now(),
        };
        assert!(
            f.is_settling(f.since),
            "just started — should still be settling"
        );
        assert!(
            f.is_settling(f.since + Duration::from_millis(10)),
            "mid-transition — should still be settling"
        );
        assert!(
            !f.is_settling(f.since + Duration::from_millis(METER_INTERP_MS as u64 + 10)),
            "past the interp window — should have stopped requesting redraws"
        );
    }

    #[test]
    fn at_interpolates_linearly_between_prev_and_value() {
        let f = MeterFrame {
            prev: 0.0,
            value: 1.0,
            peak: 1.0,
            peak_since: Instant::now(),
            since: Instant::now(),
        };
        assert_eq!(f.at(f.since), 0.0);
        assert_eq!(
            f.at(f.since + Duration::from_millis(METER_INTERP_MS as u64)),
            1.0
        );
        let mid = f.at(f.since + Duration::from_millis((METER_INTERP_MS / 2.0) as u64));
        assert!(
            (mid - 0.5).abs() < 0.01,
            "expected ~0.5 at the midpoint, got {mid}"
        );
    }

    #[test]
    fn stereo_meter_bars_never_touch() {
        let r = Rectangle::new(Point::new(10.0, 20.0), Size::new(METER_W, 200.0));
        let (left, right) = meter_split(r, 1.0, true, BAR_GAP);
        let right = right.expect("a stereo meter has a right bar");
        assert!(
            right.x >= left.x + left.width + 1.0,
            "the two bars need at least one clear pixel"
        );
        assert!(right.x + right.width <= r.x + r.width + f32::EPSILON);
    }

    #[test]
    fn mono_meter_bar_is_centred_and_text_sized() {
        let r = Rectangle::new(Point::new(10.0, 20.0), Size::new(METER_W, 200.0));
        let (mono, _) = meter_split(r, 1.0, false, BAR_GAP);
        assert!((mono.width - r.width * MONO_BAR_RATIO).abs() < 0.01);
        assert!((mono.center_x() - r.center_x()).abs() < 0.01);
        let (stereo_left, stereo_right) = meter_split(r, 1.0, true, BAR_GAP);
        let stereo_right = stereo_right.expect("a stereo meter has a right bar");
        assert!(stereo_left.width < mono.width);
        assert!((stereo_left.width - stereo_right.width).abs() < f32::EPSILON);
    }

    #[test]
    fn collapsed_bars_match_full_strip_bars() {
        // The collapsed meter reuses the full strip's stereo VU
        // column and bar gap exactly; only its position differs
        // (centred in the collapsed channel). Mono keeps its
        // full width, centred in the same column.
        let full_r = Rectangle::new(Point::new(10.0, 20.0), Size::new(METER_W, 200.0));
        let (full_l, full_r2) = meter_split(full_r, 1.0, true, BAR_GAP);
        let full_r2 = full_r2.expect("a stereo meter has a right bar");
        let (full_mono, _) = meter_split(full_r, 1.0, false, BAR_GAP);
        let collapsed_r =
            Rectangle::new(Point::new(10.0, 20.0), Size::new(METER_W, 200.0));
        let (left, right) = meter_split(collapsed_r, 1.0, true, BAR_GAP);
        let right = right.expect("a stereo meter has a right bar");
        assert!((left.width - full_l.width).abs() < f32::EPSILON);
        assert!((right.width - full_r2.width).abs() < f32::EPSILON);
        let gap = right.x - (left.x + left.width);
        assert!((gap - BAR_GAP).abs() < f32::EPSILON);
        let (mono, _) = meter_split(collapsed_r, 1.0, false, BAR_GAP);
        assert!((mono.width - full_mono.width).abs() < f32::EPSILON);
        assert!((mono.center_x() - collapsed_r.center_x()).abs() < 0.01);
    }

    #[test]
    fn collapsed_level_stripes_are_equal_and_detached_from_bars() {
        // Canvas = collapsed content width (38 at scale 1); the
        // full strip's 13-wide stereo VU column is centred in it.
        // Stripes are COLLAPSED_STRIPE_LEN long on both sides, for
        // a pair and for a mono bar alike, and start
        // COLLAPSED_STRIPE_GAP out from the bars' outer edges (the
        // guard outside the canvas stays open).
        let canvas_w = 38.0;
        let column_x = (canvas_w - METER_W) / 2.0;
        let r = Rectangle::new(
            Point::new(column_x, 10.0),
            Size::new(METER_W, 205.0),
        );
        let (pair_left, pair_right) =
            level_stripe_spans(r, canvas_w, 1.0, true, BAR_GAP);
        let expect_len = COLLAPSED_STRIPE_LEN;
        assert!((pair_left.width - expect_len).abs() < f32::EPSILON);
        assert!((pair_right.width - expect_len).abs() < f32::EPSILON);
        assert!(pair_left.x > 0.0, "pair left stripe stops short of the edge");
        assert!(
            pair_right.x + pair_right.width < canvas_w,
            "pair right stripe stops short of the edge"
        );
        for second in [true, false] {
            let (left, right_s) =
                level_stripe_spans(r, canvas_w, 1.0, second, BAR_GAP);
            let (left_bar, right_bar) =
                meter_split(r, 1.0, second, BAR_GAP);
            let right_edge = right_bar
        .as_ref()
        .map_or(left_bar.x + left_bar.width, |b| b.x + b.width);
            assert!(
                (left_bar.x - (left.x + left.width) - COLLAPSED_STRIPE_GAP).abs()
                    < f32::EPSILON,
                "left stripe ends a little off the left bar"
            );
            assert!(
                (right_s.x - right_edge - COLLAPSED_STRIPE_GAP).abs() < f32::EPSILON,
                "right stripe starts a little off the right bar"
            );
            assert!(
                (left.width - pair_left.width).abs() < f32::EPSILON,
                "mono and pair left stripes have the same length"
            );
            assert!(
                (right_s.width - pair_right.width).abs() < f32::EPSILON,
                "mono and pair right stripes have the same length"
            );
            assert!(left.width > 0.0 && right_s.width > 0.0);
            assert!(left.x >= 0.0 && right_s.x + right_s.width <= canvas_w);
        }
        // Pair stripes are symmetric.
        assert!((pair_left.width - pair_right.width).abs() < f32::EPSILON);
        // Every ruler level lands inside the meter height.
        for db in RULER_TICKS {
            let y = meter_y(r, db);
            assert!(y >= r.y && y <= r.y + r.height, "{db} dB tick at {y}");
        }
    }

    #[test]
    fn the_lowest_cap_position_is_minus_64_5_db() {
        assert!((t_to_db(CAP_T) + 64.5).abs() < 1e-4);
        assert!((t_to_db(0.0) + 65.0).abs() < 1e-4);
        let lowest = 10f32.powf(-64.5 / 20.0);
        assert!((vol_to_t(lowest) - CAP_T).abs() < 1e-4);
        assert!((db_to_t(-64.5) - CAP_T).abs() < 1e-4);
    }

    #[test]
    fn one_wheel_notch_follows_the_rme_curve_step() {
        // The step TotalMix shows: about 1.2 dB at the bottom of the
        // throw, 0.6 dB at -20 dB and 0.3 dB at and above the knee.
        let step_at = |db: f32| {
            let vol = 10f32.powf(db / 20.0);
            let p = wheel_p(vol_to_p(vol), 1.0, false);
            20.0 * p_to_vol(p).log10() - db
        };
        assert!((step_at(-65.0) - 1.19).abs() < 0.05, "bottom: {}", step_at(-65.0));
        assert!((step_at(-20.0) - 0.62).abs() < 0.05, "-20 dB: {}", step_at(-20.0));
        assert!((step_at(0.0) - 0.26).abs() < 0.05, "0 dB: {}", step_at(0.0));
        assert!((step_at(3.0) - 0.26).abs() < 0.05, "+3 dB: {}", step_at(3.0));
    }

    #[test]
    fn shift_wheel_divides_the_step_by_four() {
        let vol = 10f32.powf(-20.0 / 20.0);
        let plain = wheel_p(vol_to_p(vol), 1.0, false);
        let fine = wheel_p(vol_to_p(vol), 1.0, true);
        let plain_db = 20.0 * p_to_vol(plain).log10() + 20.0;
        let fine_db = 20.0 * p_to_vol(fine).log10() + 20.0;
        assert!(
            (fine_db - plain_db / 4.0).abs() < 0.02,
            "fine {fine_db} must be a quarter of plain {plain_db}"
        );
    }

    #[test]
    fn wheel_position_clamps_to_the_throw() {
        assert_eq!(wheel_p(0.999, 5.0, false), 1.0);
        assert_eq!(wheel_p(0.001, -5.0, false), 0.0);
        // Mute is the bottom of the throw: one notch up leaves it.
        assert!(p_to_vol(wheel_p(vol_to_p(0.0), 1.0, false)) > 0.0);
        assert_eq!(p_to_vol(0.0), 0.0);
    }

    #[test]
    fn fader_centerline_aligns_with_the_ruler_ticks() {
        let meter = Rectangle::new(Point::ORIGIN, Size::new(METER_W, 350.0));
        let track = Rectangle::new(Point::ORIGIN, Size::new(TRACK_W, 350.0));
        for (db, value) in [
            (-60.0, 10f32.powf(-60.0 / 20.0)),
            (-40.0, 10f32.powf(-40.0 / 20.0)),
            (-20.0, 10f32.powf(-20.0 / 20.0)),
            (-10.0, 10f32.powf(-10.0 / 20.0)),
            (-6.0, 10f32.powf(-6.0 / 20.0)),
            (0.0, 1.0),
            (3.0, 10f32.powf(3.0 / 20.0)),
        ] {
            let on_ruler = meter_y(meter, db);
            let on_fader = track_value_y(track, value, (0.0, 2.0));
            assert!(
                (on_ruler - on_fader).abs() < 1e-4,
                "cap centre at {db} dB must align with the ruler tick: {on_fader} vs {on_ruler}"
            );
        }
    }

    #[test]
    fn meter_zones_cover_the_scale_in_order() {
        let mut lower = FLOOR_DB;
        for (upper, _) in meter_zones() {
            assert!(upper > lower);
            lower = upper;
        }
        assert_eq!(lower, TOP_DB);
    }

    #[test]
    fn the_rms_bar_is_sine_normalised_like_totalmix() {
        // A full-scale sine (true RMS -3.01 dB) reads 0 dB on the bar.
        let sine_rms = std::f32::consts::FRAC_1_SQRT_2;
        assert!((rms_display_level(sine_rms, true) - 1.0).abs() < 1e-4);
        // Programme at true RMS -1.6 dB (the desk tone) reads +1.4 dB:
        // inside the red section above 0 dB, as in TotalMix.
        let desk = 10f32.powf(-1.6 / 20.0);
        let shown_db = 20.0 * rms_display_level(desk, true).log10();
        assert!((shown_db - 1.4).abs() < 0.05, "desk tone bar read {shown_db} dB");
        assert_eq!(rms_display_level(0.0, true), 0.0);
        // RMS +3dB off: the true RMS level, unscaled.
        assert!((rms_display_level(sine_rms, false) - sine_rms).abs() < 1e-4);
    }

    #[test]
    fn ovr_lights_from_minus_point_one_db() {
        assert!(!is_overload(10f32.powf(-0.2 / 20.0)));
        assert!(is_overload(10f32.powf(-0.1 / 20.0)));
        assert!(is_overload(2.0), "the +6 dB display range is still overload");
    }

    #[test]
    fn the_scale_has_six_db_of_headroom_and_a_three_db_line() {
        assert_eq!(TOP_DB, 6.0);
        assert_eq!(METER_RED_DB, 3.0);
        assert!(RULER_TICKS.contains(&-3.0), "the green RMS calibration tick");
        assert!((meter_y(
            Rectangle::new(Point::ORIGIN, Size::new(10.0, 100.0)),
            6.0
        ) - 0.0)
            .abs() < 0.01);
        assert!(
            meter_y(Rectangle::new(Point::ORIGIN, Size::new(10.0, 100.0)), 3.0) > 0.0
        );
    }

    /// Drive a bus meter the way the canvas does: one `advance_bus` per
    /// frame, then draw what `shown` returns at that frame.
    fn drive_bus(level: f32, to: f32, release: f32, frame_ms: u64, secs: f32) -> (f32, f32) {
        let start = Instant::now();
        let mut frame = MeterFrame {
            prev: level,
            value: level,
            peak: level,
            peak_since: start,
            since: start,
        };
        let mut now = start;
        while now.duration_since(start).as_secs_f32() < secs {
            now += Duration::from_millis(frame_ms);
            frame = advance_bus(
                frame,
                to,
                to,
                true,
                MeterBallistics {
                    bar_release_db_s: release,
                    ..MeterBallistics::TOTALMIX_REFERENCE
                },
                now,
            );
        }
        (frame.shown(now), now.duration_since(start).as_secs_f32())
    }

    #[test]
    fn a_falling_bus_meter_releases_at_its_rate_at_any_frame_rate() {
        for rate in [10.0, 25.0] {
            for frame_ms in [16, 33, METER_FRAME_MS, METER_STILL_POLL_MS] {
                let (shown, elapsed) = drive_bus(1.0, 0.0, rate, frame_ms, 1.0);
                let db = 20.0 * shown.log10();
                assert!(
                    (db + rate * elapsed).abs() < 0.2,
                    "{rate} dB/s, {frame_ms} ms frames: {db:.2} dB after {elapsed:.3} s, want {:.2}",
                    -rate * elapsed
                );
            }
        }
    }

    #[test]
    fn the_uc_bar_falls_as_fast_as_totalmix_draws_it() {
        // Measured on TotalMix FX with the UC: from -6 dBFS into silence
        // the bar passes -30 dB about one second later (25 dB/s).
        let ucx_rate = MeterBallistics::TOTALMIX_REFERENCE.bar_release_db_s;
        let uc_rate = MeterBallistics::TOTALMIX_UC.bar_release_db_s;
        let start = 10f32.powf(-6.0 / 20.0);
        let (shown, _) = drive_bus(start, 0.0, uc_rate, 33, 1.0);
        let db = 20.0 * shown.log10();
        assert!(
            (db + 31.0).abs() < 1.0,
            "UC bar at {db:.1} dB after 1 s, TotalMix -31"
        );
        let (shown, _) = drive_bus(start, 0.0, ucx_rate, 33, 1.0);
        assert!(20.0 * shown.log10() > -17.0, "the UCX keeps its 10 dB/s");
    }

    #[test]
    fn a_rising_bus_level_is_drawn_on_the_frame_it_arrives() {
        let (shown, _) = drive_bus(0.01, 0.5, 10.0, METER_FRAME_MS, 0.001);
        assert!(
            (shown - 0.5).abs() < 1e-6,
            "drew {shown}, the device says 0.5"
        );
    }

    #[test]
    fn a_disconnected_bus_falls_at_the_release_rate() {
        let start = Instant::now();
        let old = MeterFrame {
            prev: 1.0,
            value: 1.0,
            peak: 1.0,
            peak_since: start,
            since: start,
        };
        let rate = MeterBallistics::default().bar_release_db_s;
        let next = advance_bus(old, 1.0, 1.0, false, MeterBallistics::default(), start + Duration::from_millis(50));
        let expected = 10f32.powf(-rate * 0.05 / 20.0);
        assert!(
            (next.value - expected).abs() < 1e-4,
            "disconnected meter should release {rate} dB/s: {} vs {expected}",
            next.value
        );
    }

    #[test]
    fn the_bus_peak_line_holds_then_falls_at_the_device_rate() {
        // The snapshot carries the raw peak word; the canvas owns the
        // hold (2 s) and the fall (10 dB/s on the UCX ballistics), so
        // silence after a peak keeps the line up, then lets it down.
        let b = MeterBallistics::TOTALMIX_REFERENCE;
        let start = Instant::now();
        let mut frame = MeterFrame {
            prev: 1.0,
            value: 1.0,
            peak: 1.0,
            peak_since: start,
            since: start,
        };
        // Raw peak gone: the line holds through the first two seconds.
        frame = advance_bus(frame, 0.0, 0.0, true, b, start + Duration::from_millis(1000));
        assert_eq!(frame.peak, 1.0, "the line holds");
        // Still held just inside the hold window.
        frame = advance_bus(frame, 0.0, 0.0, true, b, start + Duration::from_millis(1900));
        assert_eq!(frame.peak, 1.0, "the line still holds");
        // One second past the hold it has fallen 10 dB.
        frame = advance_bus(frame, 0.0, 0.0, true, b, start + Duration::from_millis(3000));
        let db = 20.0 * frame.peak.log10();
        assert!((db + 10.0).abs() < 1.5, "peak line at {db:.1} dB, want about -10");
        // A fresh raw peak above the line takes over at once.
        frame = advance_bus(frame, 0.0, 0.8, true, b, start + Duration::from_millis(3100));
        assert_eq!(frame.peak, 0.8, "a new peak replaces the falling line");
    }

    #[test]
    fn meter_zone_colors_match_the_three_totalmix_bands() {
        let at = |db: f32| meter_zone_color(10f32.powf(db / 20.0));
        assert_eq!(at(-12.0), theme::mgreen());
        assert_eq!(at(-3.0), theme::mgreen());
        assert_eq!(at(-2.9), theme::ysim());
        assert_eq!(at(0.0), theme::ysim());
        assert_eq!(at(0.1), theme::mred());
        assert_eq!(meter_zone_color(0.0), theme::mgreen());
    }
}
