//! A single channel strip: label + type tag, mute/solo, 48V/PAD, fader+VU,
//! dB readout (double-click to edit), pan readout.

use iced::advanced::text as advanced_text;
use iced::keyboard::Modifiers;
use iced::widget::canvas::{self, Canvas, Frame, Geometry};
use iced::widget::{button, column, container, mouse_area, row, text, text_input, tooltip, Pin, Stack};
use iced::{alignment, mouse, Color, Element, Length, Point, Rectangle, Renderer, Theme, Vector};
use std::time::Instant;
use totalcontrol_core::ChannelId;

use crate::app::{short_label, Message};
use crate::theme;
use crate::widgets::fader::{
    fader, vu_meter, BusSlot, Fader, FaderColumns, MeterFrame, CHANNEL_SLOT_W, FX_FADER_SCALE,
    FX_SLOT_W,
};
use crate::widgets::layout::{
    ChannelKind, ElementPlacement, Features, GuiLayoutConfig, LayoutTemplate, Panel, Rect,
    StripLayout, TemplateId, TEMPLATES, SUBMIX_H,
};
use crate::widgets::knob::{knob, Knob};
use crate::widgets::menu::MenuAnchor;
use crate::widgets::pause_mark::{pause_mark, LETTER_GAP_RATIO};

/// Base sizes at `scale == 1.0` (`theme::SCALE_DEFAULT`) — every dimension
/// in a strip is one of these times `StripParams::scale`, so the window's
/// adaptive scale (see `app::recompute_ui_scale`) resizes strips the same
/// way it resizes text.
/// Full-strip height at scale 1.0.  Every full strip is pinned to this
/// height (inputs, playback and outputs), and the Settings/Trim/EQ slideouts
/// use the same value, so a slideout always matches the channel beside it.
pub(crate) const STRIP_H: f32 = 360.0;

const SETTINGS_GLYPH: f32 = 17.0;
/// Tab glyph size for the Trim/EQ/Dynamics slideout tabs, just under
/// the gear, at `scale == 1.0`.
const TAB_GLYPH: f32 = 15.0;
/// Width of a full channel strip at `scale == 1.0`.
///
/// The 78 px content box splits into a 55 px fader canvas and a 20 px tab
/// glyph column with its gaps.  The canvas holds the 24 px VU, a 2 px gap
/// and the 26 px track; the track stays on the content's centre line.
pub(crate) const STRIP_W: f32 = 90.0;

/// The message a Control Room strip's FX fader sends: FX Return on an
/// output, FX send on anything else.
fn fx_message(cid: ChannelId, db: f32) -> Message {
    match cid {
        ChannelId::Output(idx) => Message::FxReturnChanged(idx, db),
        _ => Message::FxSendChanged(cid, db),
    }
}

/// Linear amplitude to dB, for the FX fader's value field.
fn db_of(linear: f32) -> f32 {
    if linear <= 0.000_01 {
        -65.0
    } else {
        (20.0 * linear.log10()).clamp(-65.0, 6.0)
    }
}
/// Geometry of a collapsed strip, derived from the same resolved
/// `StripLayout` the full strip renders from. Rows line up with the
/// full strip's rows at the same y:
///
/// - the M button sits on the full strip's button row, at its height;
/// - the S (or CUE) button sits directly under it, on the full
///   strip's numeric-readout row, at that row's height;
/// - the VU element starts right below, at exactly the same y and
///   with exactly the same height as the full strip's fader canvas,
///   so a collapsed meter and an expanded meter read on the same
///   scale and can be compared visually;
/// - the expand button sits on the full strip's level-readout row.
///
/// The rotated name occupies the header/pan space above the M
/// button; a spacer between the name and M absorbs whatever is left
/// so M lands exactly on the button row.
struct CollapsedGeometry {
    /// Card-top padding above the rotated name: the full layout's
    /// content y.
    top_pad: f32,
    /// Gap between stacked rows: the full layout's row gap.
    gap: f32,
    /// Height of the M button (full button row) and of the second
    /// button (full readout row), and their shared width.
    button_h: f32,
    second_h: f32,
    button_w: f32,
    /// Height of the expand button: the full layout's level row.
    expand_h: f32,
    /// Filler between the rotated name and the M button so M starts
    /// exactly on the full strip's button row.
    spacer_h: f32,
    /// Side padding that leaves exactly `button_w` for the buttons.
    side_pad: f32,
    /// The meter's y from the card top and its height: the full
    /// strip's fader canvas rect.
    meter_top: f32,
    meter_h: f32,
    /// Height of the bottom display face: the full strip's submix
    /// selector rect, so the collapsed footer band is exactly as
    /// tall as the selector it stands in for.
    submix_h: f32,
}

fn collapsed_geometry(layout: &StripLayout, scale: f32) -> CollapsedGeometry {
    let canvas = layout.fader_canvas;
    let button = layout.rect(ElementPlacement::ButtonLeft);
    let button_h = button.map_or(ICON_BTN_H * scale, |r| r.height);
    let button_w = button.map_or(0.0, |r| r.width);
    let second_h = layout
        .rect(ElementPlacement::ReadoutLeft)
        .map_or(button_h, |r| r.height);
    let expand_h = layout
        .face(ElementPlacement::Minimize)
        .or_else(|| layout.rect(ElementPlacement::Level))
        .map_or(ICON_BTN_H * scale, |r| r.height);
    let gap = layout
        .rect(ElementPlacement::Level)
        .map_or(theme::SPACE_HAIRLINE * scale, |level| {
            (level.y - canvas.bottom()).max(0.0)
        });
    let top_pad = layout.content.y;
    // Rows above M, top to bottom: rotated name, spacer, M — a gap
    // on each side of the spacer. The spacer takes whatever the
    // button row's full-strip y leaves.
    let above_mute = top_pad + ROTATED_LABEL_LEN * scale + 2.0 * gap;
    let button_top = button.map_or(above_mute, |r| r.y);
    CollapsedGeometry {
        top_pad,
        gap,
        button_h,
        second_h,
        button_w,
        expand_h,
        spacer_h: (button_top - above_mute).max(0.0),
        side_pad: ((COLLAPSED_W * scale - button_w) / 2.0).max(0.0),
        meter_top: canvas.y,
        meter_h: canvas.height,
        submix_h: layout
            .rect(ElementPlacement::Submix)
            .map_or(SUBMIX_H * scale, |r| r.height),
    }
}

/// The resolved layout for one strip: the user document's template
/// when it loads, otherwise the built-in template for the same id
/// with the document's geometry, otherwise the standard composition.
/// Both the full strip and the collapsed strip read their geometry
/// from this one resolution.
fn strip_layout(p: &StripParams) -> StripLayout {
    let kind = match p.cid {
        ChannelId::Input(_) => ChannelKind::Input,
        ChannelId::Playback(_) => ChannelKind::Playback,
        ChannelId::Output(_) => ChannelKind::Output,
    };
    let template_id = TemplateId::for_channel(kind, p.stereo_linked, p.connection_features);
    let built_in = TEMPLATES
        .iter()
        .find(|spec| spec.id == template_id)
        .map(|spec| LayoutTemplate::from_spec(*spec));
    p.layout
        .template(template_id)
        .or(built_in.as_ref())
        .and_then(|template| p.layout.layout(template, p.scale).ok())
        .unwrap_or_else(|| StripLayout::for_kind(kind, p.scale, p.connection_features))
}
/// Collapsed strips are a glance-only readout: name, Mute/Solo (kept
/// live — see this function's own doc comment), and a VU meter; no
/// fader, no pan, no route. Width is set by the header (name + expand
/// button), not the meter, which is narrower than that on its own.
/// Deliberately the same `COLLAPSED_W` for every channel kind, output
/// strips included — collapsing is opting *out* of emphasis, so there's
/// nothing to differentiate here.
///
/// Narrowed from `60` after comparing against a live TotalMix screenshot
/// at pixel level (`Screenshot 2026-08-30 124715.png`): real collapsed
/// strips there measure ~29px against ~75px full strips — a ~0.39 ratio,
/// well under half, not the ~0.6 ours had. `44` keeps that same ratio
/// against the current (wider) `STRIP_W` while still leaving room for
/// the existing `vu_meter` widget's own fixed meter/ruler column plus
/// padding without clipping it — matching TotalMix's exact ~0.39 would
/// need a narrower meter widget too, not attempted this pass.
pub(crate) const COLLAPSED_W: f32 = 44.0;

/// Height of the collapsed strip's M/S/CUE and expand rows.
const ICON_BTN_H: f32 = 14.0;

/// Width (at `scale == 1.0`) of the Route flyout `app.rs` opens over a
/// strip's right neighbor — `pub(crate)` because `app.rs` needs it to
/// size the popover. Settings doesn't use this: it pushes the row instead
/// of overlaying it, sized to match the strip's own width (see the
/// reference design), not a fixed constant — see `FlyoutKind`.
pub(crate) const FLYOUT_W: f32 = 140.0;

/// The EQ slideout grid (`app.rs::eq_popover`, the one definition used
/// for every hardware input and output): four stacks — a row-label
/// stack plus one stack per band. Every dimension derives from the
/// knob footprint and the flyout guard padding at compile time, so the
/// slideout width is exactly label + three knobs + guards, with no
/// hand-set slack.
pub(crate) const EQ_KNOB_SCALE: f32 = totalcontrol_layout::SLIDEOUTS.knob_scale;
/// One band stack's width at `scale == 1.0`: the knob box at the EQ
/// knob scale.
pub(crate) const EQ_KNOB_BOX: f32 = crate::widgets::knob::BOX_SIZE * EQ_KNOB_SCALE;
/// One band stack's height at `scale == 1.0`: the truncated
/// slideout knob box (the disc segment below the sweep chord is
/// not drawn), at the EQ knob scale. The four knob rows budget
/// this height; the width above is unchanged.
pub(crate) const EQ_KNOB_BOX_H: f32 =
    crate::widgets::knob::TRUNCATED_BOX_SIZE * EQ_KNOB_SCALE;
/// The row-label stack's text width at `scale == 1.0` (two-line labels
/// such as `gain` over `dB`).
pub(crate) const EQ_LABEL_W: f32 = totalcontrol_layout::SLIDEOUTS.label_w;
/// The label stack's cell width: the text width plus the tight gap
/// that separates the label column from the first stack.
pub(crate) const EQ_LABEL_CELL_W: f32 =
    EQ_LABEL_W + totalcontrol_layout::SLIDEOUTS.tight_gap;
/// The guard between stacks: the same padding that guards the panel
/// contents from the panel edge (`theme::FLYOUT_PAD`), and the same
/// guard the response plot stops at.
pub(crate) const EQ_GUARD: f32 = totalcontrol_layout::SLIDEOUTS.guard;
/// Width (at `scale == 1.0`) of the EQ flyout: guard padding, the
/// label stack, three knob stacks and the guards between them.
pub(crate) const EQ_FLYOUT_W: f32 =
    2.0 * totalcontrol_layout::SLIDEOUTS.pad + EQ_LABEL_CELL_W + 3.0 * EQ_KNOB_BOX + 3.0 * EQ_GUARD;

/// Height (at `scale == 1.0`) of the EQ flyout: exactly the standard
/// strip height. Top and bottom guards, the six inter-row gaps
/// (`EQ_GAPS_TOTAL`), the header and type rows, and the four knob
/// rows fit inside it without scrolling; the plot height
/// (`eq_plot::PLOT_H`) is solved from the remainder.
pub(crate) const EQ_FLYOUT_H: f32 = STRIP_H;

/// Height of the EQ slideout's row 3 (the band type buttons) at
/// scale 1: the one slideout button height (`BUTTON_H`, §2.5),
/// the fixed height the type buttons take. Budgeted in
/// `eq_plot::PLOT_H` and in the type dropdown's anchor, so the
/// panel fits its fixed height exactly instead of overflowing it
/// by the line-height excess and scrolling.
pub(crate) const EQ_TYPE_ROW_H: f32 = totalcontrol_layout::SLIDEOUTS.section_row_h;

/// Gap between the header row and the response plot below it at
/// scale 1: half the standard row gap, so the plot stands close
/// under the header and takes the saved height itself.
pub(crate) const EQ_PLOT_TOP_GAP: f32 = totalcontrol_layout::SLIDEOUTS.plot_top_gap;

/// Gap between the response plot and the type row below it at
/// scale 1: the standard slideout row gap, so the type selector
/// buttons keep at least the minimum button distance (§2.5) from
/// the plot over them. The plot takes the saved height itself.
pub(crate) const EQ_PLOT_GAP: f32 = totalcontrol_layout::SLIDEOUTS.plot_gap;

/// Gap between successive knob rows (gain, freq, Q, low cut) at
/// scale 1: the truncated segment of the slideout knob, so the
/// rows step by one full knob box. The panel lays out upward
/// from its bottom knob rows at that pitch; the plot takes the
/// height that remains.
pub(crate) const EQ_KNOB_GAP: f32 = totalcontrol_layout::SLIDEOUTS.knob_gap;

/// Gap below the EQ panel's type row, before the gain row, at
/// scale 1. The low-cut frequency knob is a unit knob (`Hz` inside
/// its disc): no label row stands under it, and the EQ plot
/// (`eq_plot::PLOT_H`) funds its full-disc segment.
pub(crate) const EQ_TYPE_GAP: f32 = totalcontrol_layout::SLIDEOUTS.type_gap;

/// The EQ panel's six inter-row gaps at scale 1, in row order:
/// header→plot at `EQ_PLOT_TOP_GAP`, type→gain at `EQ_TYPE_GAP`,
/// plot→type at `EQ_PLOT_GAP`, and the three knob-row gaps
/// at `EQ_KNOB_GAP`.
/// Budgeted in `eq_plot::PLOT_H` and in the panel-budget test, so
/// the grid fits its fixed height exactly.
pub(crate) const EQ_GAPS_TOTAL: f32 = EQ_PLOT_TOP_GAP + EQ_TYPE_GAP + EQ_PLOT_GAP + 3.0 * EQ_KNOB_GAP;

/// The channel title's geometry, measured from the strip card's top
/// (`CONTENT_Y` in the layout metrics — the y every strip's name rect
/// starts at) and its height (`NAME_H`, equal to `TEXT_STRIP_NAME`).
/// The EQ slideout's first row (`EQ_TOP` / `EQ_HEADER_H` below) is
/// centred on this row, so its baseline sits at the same distance
/// from the panel top as the channel title's does from the strip
/// top, by construction.
pub(crate) const TITLE_TOP: f32 = totalcontrol_layout::CONTENT_Y;
/// Height of the channel title row (`NAME_H` at scale 1).
pub(crate) const TITLE_H: f32 = totalcontrol_layout::NAME_H;

/// Height of the EQ slideout's row 1 at scale 1: the one mixer
/// button height (`BUTTON_H`, the front M/S/CUE height). The EQ
/// and hamburger button faces are this tall and take the standard
/// button font, like every slideout button face (GUI-SPEC §2.5).
pub(crate) const EQ_HEADER_H: f32 = totalcontrol_layout::SLIDEOUTS.header_h;

/// Width of the EQ slideout's hamburger button at scale 1: a little
/// wider than the header height. The hamburger is its own element
/// with its own size; it does not take the EQ button's width (the
/// enable button hugs its label — GUI-SPEC §4.5).
pub(crate) const EQ_HAM_W: f32 = totalcontrol_layout::SLIDEOUTS.ham_w;
/// Top inset of the EQ slideout's row 1 at scale 1: `TITLE_TOP`
/// shifted up by half the header row's overflow past `TITLE_H`,
/// so the taller header row's centre is the channel title row's
/// centre — the EQ title's baseline stays at the same distance
/// from the panel top as the channel name's does from the strip
/// top, while the glyphs centre on their taller faces.
pub(crate) const EQ_TOP: f32 = TITLE_TOP - (EQ_HEADER_H - TITLE_H) / 2.0;

/// Width of the Dynamics flyout at `scale == 1.0`: the shared
/// slideout grid's width, the same panel width as the EQ flyout
/// (`totalcontrol_layout::Slideouts::panel_width`).
pub(crate) const DYN_FLYOUT_W: f32 = EQ_FLYOUT_W;

/// The runtime width at `scale == 1.0` of one slideout panel under
/// the effective layout document.
pub(crate) fn slideout_width(
    layout: &GuiLayoutConfig,
    panel: totalcontrol_layout::SlideoutPanel,
) -> f32 {
    layout
        .slideouts
        .panel_width(&layout.visual, panel)
}

/// Which flyout (at most one, and only one per strip) is open — the gear
/// icon opens `Settings` (48V/PAD/Sensitivity, moved out of the strip's
/// own vertical flow so it doesn't grow/shrink the whole card; Gain stays
/// inline instead — see `app.rs::settings_popover`'s doc comment for why),
/// the route trigger opens `Route` (which output bus), the EQ trigger
/// (analog inputs only) opens `Eq` (3-band + low-cut, see
/// `app.rs::eq_popover`), and the "T" trigger (every hardware input, see
/// `StripParams::has_trim`) opens `Trim` (see `app.rs::trim_popover`).
/// All render as the same kind of animated panel sliding out over the
/// strip's right neighbor — see `app.rs::with_flyout` (Route) and
/// `mixer_view`'s input loop (Settings/Eq/Trim, which push the row
/// instead).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FlyoutKind {
    Route,
    Settings,
    Eq,
    Dynamics,
    Trim,
}

/// The full (uncollapsed) width for a given channel — every channel kind
/// renders at the same width. Takes `cid` (unused) rather than being a
/// bare constant so `app.rs::set_collapsed`/`rendered_strip_width` don't
/// need to change if a future kind ever needs to differ again.
pub(crate) fn full_width(_cid: ChannelId) -> f32 {
    STRIP_W
}

/// Slideout speed, independent of the panel width: a 90 px Settings panel
/// still takes 90 ms, while a 248 px EQ panel takes 248 ms instead of
/// racing through the same 90 ms. One pixel per millisecond.
///
/// A width tween is a navigation aid, not an effect. A fixed duration made
/// wide panels slide visibly faster than narrow ones; a fixed speed keeps
/// the motion even.
const COLLAPSE_SPEED_PX_PER_MS: f32 = 1.0;
/// Shortest any width tween runs. A strip's collapse covers only
/// ~40 units — 40 ms at the fixed speed, a blink — so small moves
/// take this long instead; wide panels keep the fixed speed.
const COLLAPSE_MIN_MS: f32 = 160.0;

#[derive(Clone, Copy, Debug)]
pub struct CollapseAnim {
    pub prev: f32,
    pub value: f32,
    pub since: Instant,
}

impl CollapseAnim {
    fn duration_ms(&self) -> f32 {
        let dist = (self.value - self.prev).abs();
        if dist <= f32::EPSILON {
            return 0.0;
        }
        (dist / COLLAPSE_SPEED_PX_PER_MS).max(COLLAPSE_MIN_MS)
    }

    pub fn at(&self, now: Instant) -> f32 {
        let duration = self.duration_ms();
        if duration <= f32::EPSILON {
            return self.value;
        }
        let t = (now.duration_since(self.since).as_secs_f32() * 1000.0 / duration)
            .clamp(0.0, 1.0);
        self.prev + (self.value - self.prev) * t
    }

    pub fn is_settling(&self, now: Instant) -> bool {
        let duration = self.duration_ms();
        duration > f32::EPSILON
            && now.duration_since(self.since).as_secs_f32() * 1000.0 < duration
    }
}

pub struct StripParams<'a> {
    pub cid: ChannelId,
    /// The layout source for this strip: the user document when it loads,
    /// otherwise the built-in defaults.
    pub layout: &'a GuiLayoutConfig,
    /// The connection's effective optional controls.  The runtime chooses a
    /// no-FX template when the unit lacks them; a layout document cannot add
    /// an element the connection does not provide.
    pub connection_features: Features,
    pub output_idx: usize,
    /// Human label of the current submix/output bus (device-derived).
    pub bus_label: String,
    /// Whether the connection this strip is drawn for can drive RME's own
    /// protocol (see `RmeDevice::protocol_features`). False on the
    /// class-compliant personality, where EQ, Trim, Phase, Split and
    /// Loopback would only be able to fail: they are left out entirely,
    /// the same thing the `has_*` flags above already do for features a
    /// channel does not have.
    pub protocol_features: bool,
    /// Whether this backend can toggle a playback pair's stereo split
    /// (see `RmeDevice::stereo_split_supported`).  Separate from
    /// `protocol_features`: the UCX v1 backend supports the split through
    /// its matrix model without the full RME feature set.
    pub stereo_split_supported: bool,
    pub name: String,
    pub type_tag: Option<(&'static str, Color)>,
    pub vol: f32,
    pub pan: i8,
    /// Neither the source nor the selected submix has a left/right pair:
    /// draw `MONO` in the T2 box instead of a pan or balance knob.
    pub mono_placeholder: bool,
    /// Hardware-output balance is available for this strip (UC: unequal
    /// left/right output levels; UCX/other backends not implemented).
    pub output_balance_supported: bool,
    /// FX send (inputs and software playback) or FX Return (outputs), in dB.
    /// `None` on a backend without the FX bus. Drawn as the thin fader to
    /// the right of the main one, as TotalMix does.
    pub fx_level: Option<f32>,
    pub meter: MeterFrame,
    /// Whether `meter` is a real reading on the active backend — see
    /// `fader::draw_meter`'s doc comment.
    pub meter_available: bool,
    /// Set only when this strip represents a LINKED pair — the right
    /// channel's own meter, splitting the meter column into two thin
    /// bars (see `fader::Fader::meter2`'s own doc comment). `None` for
    /// every unlinked/mono strip.
    pub meter2: Option<MeterFrame>,
    pub meter2_available: bool,
    /// Slow M1 readout values: left and right channel of the strip.  They
    /// are sampled by the app at a fixed interval, not at meter tick rate.
    pub readout: [Option<f32>; 2],
    /// When the device service owns metering, the main fader reads this
    /// shared bus from its own canvas instead of the view's meter frames.
    pub meter_bus: Option<
        std::sync::Arc<std::sync::Mutex<crate::device_service::MeterSnapshot>>,
    >,
    pub meter_slot: Option<BusSlot>,
    /// Trim in dB applied to the bus meter, so the strip shows the signal
    /// after trim exactly like the view-fed path.
    pub meter_trim: f32,
    /// Colour of this strip's fader cap when it belongs to a fader group:
    /// the temporary group, a stored group, or the group being edited.
    pub fader_group: Option<Color>,
    /// While a group-assignment session is open, a plain click on the fader
    /// picks the strip instead of dragging it.
    pub fader_select_only: bool,
    /// A fader-link edit session is open: only clicks on the cap itself
    /// toggle membership (the host's rule).  Set by `app::strip_params`.
    pub fader_cap_only: bool,
    pub has_48v: bool,
    pub has_pad: bool,
    pub has_instrument: bool,
    pub phantom: bool,
    pub pad: bool,
    pub instrument: bool,
    /// Whether this input has a preamp gain control at all (Mic and
    /// Instrument only — Line/SPDIF/ADAT inputs have no gain knob).
    pub has_gain: bool,
    /// Raw hardware gain units, not dB — see `Message::Gain`.
    pub gain: u32,
    /// Right-side gain of a linked input pair, when it differs from the left.
    /// The Gain knob shows both values, left above right.
    pub gain_right: Option<u32>,
    pub gain_max: u32,
    /// Inputs 3/4 use 0.5 dB units; display `gain / 2.0` dB.
    pub gain_half: bool,
    /// Whether this input has a sensitivity switch (Instrument only).
    pub has_sensitivity: bool,
    /// `true` = +4dBu, `false` = -10dBV.
    pub sensitivity_plus4: bool,
    /// Whether this input has the UCX three-value Level control.
    pub has_level: bool,
    /// Current Level label (`-10dBV`, `+4dBu`, `LoGain`).
    pub level: totalcontrol_core::InputLevel,
    /// Raw field-4 Level Range code currently standing.
    pub level_code: u16,
    /// Whether this input has AutoSet (UCX inputs 1/2).
    pub has_autoset: bool,
    pub autoset: bool,
    /// Whether this channel has a Dynamics panel (UCX inputs/outputs).
    pub has_dynamics: bool,
    /// Whether any Dynamics slideout section is active (the Dynamics
    /// section or Auto Level): lights the strip's D tab while the
    /// slideout is closed, the one lighting law of every slideout
    /// tab. The tab itself suppresses the light while its slideout
    /// is open.
    pub dynamics_active: bool,
    /// Whether this input has an EQ strip at all (the 4 analog inputs
    /// only — see `InputChannel::eq`).
    pub has_eq: bool,
    /// Whether any EQ slideout section is active (the EQ section or
    /// low cut): lights the strip's EQ tab while the slideout is
    /// closed, under the same one lighting law as `dynamics_active`.
    /// The tab itself suppresses the light while its slideout is open.
    pub eq_active: bool,
    /// Whether this channel has a Trim control — every hardware input
    /// (analog and digital alike, unlike `has_gain`); Playback and Output
    /// keep an empty tab slot instead.
    pub has_trim: bool,
    /// Current trim value in dB (-65..+6) — see `InputChannel::trim`.
    pub trim: f32,
    /// Whether this input has a Phase Ø invert switch — the 4 analog
    /// inputs only, and only where the backend decodes phase (the UC does
    /// not yet; see `UC-TODO-06`).
    pub has_phase: bool,
    pub phase: bool,
    /// Output-only: `OutputChannel::loopback`.
    pub loopback: bool,
    /// Whether this connection can drive the loopback register (`0x15`).
    /// Separate from `protocol_features`: the UC has no EQ/FX but does
    /// have loopback.
    pub loopback_supported: bool,
    /// Whether this channel's pair is currently a linked stereo bus
    /// (`RmeDevice::{input_pair,playback,output}_linked`, whichever
    /// matches `cid`'s kind) — TotalMix's default, shown/toggled from
    /// the Settings flyout for every channel kind.
    pub stereo_linked: bool,
    /// Which flyout (if any) is currently open *for this strip* — lights
    /// up the matching trigger (gear icon for `Settings`); `app.rs`
    /// owns the actual popover content.
    pub open_flyout: Option<FlyoutKind>,
    /// Whether this strip's submix selector menu (the central menu
    /// card over the bottom selector button) is the open one —
    /// lights the selector face.
    pub submix_menu_open: bool,
    pub mute: bool,
    /// First mute group (1-based) holding this channel, if any.
    /// Set by `app::finish_params`.
    pub mute_group: Option<usize>,
    /// Any mute group holding this channel is engaged.  The button
    /// face is circled bright exactly then (unless plain-lit or draft).
    pub mute_group_on: bool,
    /// Draft label while an edit session for this mute place holds
    /// the channel in its pending membership.  Shows the place number.
    pub mute_draft: Option<usize>,
    pub solo: bool,
    /// First solo group (1-based) holding this channel, if any.
    pub solo_group: Option<usize>,
    /// Any solo group holding this channel is engaged.
    pub solo_group_on: bool,
    /// Draft label while an edit session for this solo place holds
    /// the channel in its pending membership.
    pub solo_draft: Option<usize>,
    /// PFL replaces Solo for this input or playback strip (Control Room
    /// setting).  This is the presented control, not its state.
    pub pfl: bool,
    /// The presented PFL control is active.  Independent of `solo`.
    pub pfl_active: bool,
    /// Off, but held for the sidebar's Mute / Solo master to bring back
    /// (`theme::armed_outline_toggle`). Set by `app::finish_params`.
    pub mute_armed: bool,
    pub solo_armed: bool,
    /// Individual mute selection `s` (reference Chan Mute / solo bit 6).
    /// Survives a suspended master.  Mode-agnostic: the served selection in
    /// TC mode, the held individual value standalone.  Set by `finish_params`.
    pub mute_selected: bool,
    pub solo_selected: bool,
    /// Global Mute / Solo master enable `e` (true engaged, false suspended).
    pub mute_global_on: bool,
    pub solo_global_on: bool,
    /// A mute / solo group is the active edit group `a` (membership-edit
    /// mode).  In edit mode a click toggles membership, not the selection.
    pub mute_edit_active: bool,
    pub solo_edit_active: bool,
    pub cue: bool,
    /// Whether this backend can cue outputs at all.  False leaves the
    /// right button slot empty instead of drawing a dead CUE button.
    pub cue_supported: bool,
    /// `Some(linked)` when this output is the assigned Speaker B monitor:
    /// the strip shows a LINK button (ganged to Main) instead of CUE. `None`
    /// for every other channel, which keeps CUE.
    pub speaker_b_link: Option<bool>,
    pub default_vol: f32,
    pub editing: bool,
    pub edit_buf: &'a str,
    /// The name field is open for typing (`Message::RenameStart`), with
    /// what has been typed so far. Set by `app::finish_params`.
    pub renaming: bool,
    pub rename_buf: &'a str,
    pub drag_range: Option<(f32, f32)>,
    pub modifiers: Modifiers,
    pub collapsed: bool,
    pub collapse_anim: Option<CollapseAnim>,
    pub scale: f32,
    pub hovered: bool,
    /// This output strip is the current submix destination (TotalMix's
    /// lighter active-output card).
    pub active_surface: bool,
    /// `name` is the user's own label; do not strip a hardware "PCM "/"OUT "
    /// prefix from it, unlike the original names.
    pub name_custom: bool,
    /// The name is fixed by the app (Control Room destinations) and must not
    /// be replaced by a user label.
    pub name_locked: bool,
    /// Double-clicking the name may open the rename field. Control Room
    /// channels set this off: the name still selects the channel.
    pub renameable: bool,
    /// The channel is under Mackie Control remote control: the name shows
    /// in the remote tint, like TotalMix's brown name field.
    pub mackie_remote: bool,
    /// The strip colour assigned in the Channel Layout dialog: the whole
    /// card takes it as a background tint. The name never takes it: the
    /// name shows in the remote tint under Mackie control and in the
    /// standard name colour otherwise.
    /// `None` is the default appearance.
    pub assigned_colour: Option<Color>,
}

/// A button's own padding-based centering isn't reliable across glyphs of
/// different intrinsic width (e.g. "S" sat visibly left of center while "M"
/// looked fine) — force it explicitly instead of trusting the default. The
/// default 1.2x line-height also reserves descender space these glyphs
/// (M, S, no descenders) never use, which reads as "sitting too high" once
/// centered — tightening it to 1:1 removes that residual vertical bias.
pub(crate) fn centered_label<'a>(s: &'a str, size: f32) -> Element<'a, Message> {
    container(
        text(s)
            .size(size)
            .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
                size,
            ))),
    )
    .center(Length::Fill)
    .into()
}

/// A label for a button whose face has a fixed size: the text fills the
/// content box and the renderer centres it on both axes.
pub(crate) fn centered_label_fixed<'a>(
    s: impl Into<String>,
    size: f32,
) -> Element<'a, Message> {
    text(s.into())
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )))
        .width(Length::Fill)
        .height(Length::Fill)
        .center()
        .into()
}

/// A label for a button that sizes itself around its text.  The label must
/// not fill the row, or a dialog action consumes the remaining width.
pub(crate) fn centered_label_auto<'a>(
    s: impl Into<String>,
    size: f32,
) -> Element<'a, Message> {
    text(s.into())
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )))
        .center()
        .into()
}

/// A label for a button that fills the width but keeps its natural height.
pub(crate) fn centered_label_wide<'a>(
    s: impl Into<String>,
    size: f32,
) -> Element<'a, Message> {
    text(s.into())
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )))
        .width(Length::Fill)
        .center()
        .into()
}

/// Auto-sized coloured label for link-style dialog actions.
pub(crate) fn centered_label_colored_auto<'a>(
    s: impl Into<String>,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    text(s.into())
        .size(size)
        .color(color)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )))
        .center()
        .into()
}

/// A coloured label that fills its button's content box and centres
/// on both axes: the coloured form of [`centered_label`], for buttons
/// whose text colour is state-dependent (the EQ/DYN header toggles).
pub(crate) fn centered_label_colored<'a>(
    s: &'a str,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    container(
        text(s)
            .size(size)
            .color(color)
            .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
                size,
            ))),
    )
    .center(Length::Fill)
    .into()
}

/// A row label for an opened menu or listbox: fill the row width, but keep
/// the text on the left edge.  Menus and lists read as a table of choices,
/// not as centred button faces.
pub(crate) fn left_label_wide<'a>(
    s: impl Into<String>,
    size: f32,
) -> Element<'a, Message> {
    left_label_wide_styled(s, size, None)
}

/// `left_label_wide` with an explicit text colour — the central menu
/// (`widgets::menu`) colours individual items this way.
pub(crate) fn left_label_wide_styled<'a>(
    s: impl Into<String>,
    size: f32,
    color: Option<Color>,
) -> Element<'a, Message> {
    let mut label = text(s.into())
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )))
        .width(Length::Fill);
    if let Some(color) = color {
        label = label.color(color);
    }
    label.into()
}

/// `label` with the master's pause mark before or after it, centred in a
/// button; without `paused` it is the plain centred label. The mark is a
/// fixed proportion of `size`, so every pause face shares one reference.
pub(crate) fn centered_master_label<'a>(
    label: &'a str,
    size: f32,
    color: Color,
    paused: bool,
    pause_before: bool,
) -> Element<'a, Message> {
    if !paused {
        return centered_label_fixed(label, size);
    }
    let label = text(label)
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            size,
        )));
    let mark = pause_mark(color, size);
    let content: Element<'a, Message> = if pause_before {
        row![mark, label]
            .spacing(LETTER_GAP_RATIO * size)
            .align_y(alignment::Vertical::Center)
            .into()
    } else {
        row![label, mark]
            .spacing(LETTER_GAP_RATIO * size)
            .align_y(alignment::Vertical::Center)
            .into()
    };
    container(content).center(Length::Fill).into()
}

/// Wraps a control in a hover tooltip — for the abbreviations (M, S, 48V,
/// PAD) that read as pro-audio jargon to anyone not already fluent in it.
/// A short delay so it doesn't flash on every incidental mouse-over while
/// moving across the strip toward something else.
pub(crate) fn hint<'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl Into<std::borrow::Cow<'a, str>>,
    scale: f32,
) -> Element<'a, Message> {
    hint_at(content, label, scale, theme::TEXT_DIALOG * scale)
}

/// A tooltip whose text uses the surrounding text size.  Dialog and panel
/// tooltips use this so their text matches the dialog text (the GUI spec's
/// tooltip-size rule).
pub(crate) fn hint_at<'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl Into<std::borrow::Cow<'a, str>>,
    scale: f32,
    text_size: f32,
) -> Element<'a, Message> {
    let label: std::borrow::Cow<'a, str> = label.into();
    tooltip(
        content,
        container(text(label).size(text_size).color(theme::text_primary()))
            .padding(theme::SPACE_SM * scale)
            .style(theme::panel),
        tooltip::Position::Top,
    )
    .gap(4.0 * scale)
    .delay(std::time::Duration::from_millis(400))
    .into()
}

/// Place one element at a slot from `StripLayout`.
fn pinned<'a>(
    content: impl Into<Element<'a, Message>>,
    rect: Rect,
    card: Rect,
) -> Element<'a, Message> {
    Pin::new(
        container(content.into())
            .width(Length::Fixed(rect.width))
            .height(Length::Fixed(rect.height)),
    )
    .x(rect.x)
    .y(rect.y)
    .width(Length::Fixed(card.width))
    .height(Length::Fixed(card.height))
    .into()
}

/// Fixed width of one strength readout field at scale 1: the rendered
/// width of the widest reachable readout string (`-99.9`) at the readout
/// font size.  The field is centred on the M/S/CUE button above it and
/// the text is left-aligned in the field, reserving the minus slot, so
/// the text start never moves as the value changes length.
const READOUT_FIELD_W: f32 = 26.0;

/// Pan/balance knob text: `C` at centre, otherwise `L01`…`L100` /
/// `R01`…`R100`, zero-padded to two digits (the host application's form).
pub(crate) fn pan_text(pan: i8) -> String {
    match pan.cmp(&0) {
        std::cmp::Ordering::Less => format!("L{:02}", -(pan as i16)),
        std::cmp::Ordering::Greater => format!("R{:02}", pan as i16),
        std::cmp::Ordering::Equal => "C".to_string(),
    }
}

/// Host group faces, from the decoded reference paint law (TMFX/Remote
/// channel paint 14001f907/14001f93e/14001f9a4; see the group-vs-global
/// decode §8).  Inputs per button: individual selection `s`, global enable
/// `e`, membership `m` (`mute_group`), group-effective `g` (`mute_group_on`,
/// any engaged containing group), edit-active `a`.  Derived:
///   effective L = g || (e && s)        (the audible value, lit bit)
///   circle    C = m && (!s || a || (g && !e))
///   pause     P = s && !L && !a        (selected but not audible)
/// The circle is the membership marker; it is suppressed only when the
/// channel is plainly lit by its own selection with the master ON and no
/// engaged group holding it under pause.  Pause and circle are exclusive.
/// Draft place number takes priority while an edit session holds the channel.
fn mute_effective(p: &StripParams) -> bool {
    p.mute_group_on || (p.mute_global_on && p.mute_selected)
}

fn solo_effective(p: &StripParams) -> bool {
    p.solo_group_on || (p.solo_global_on && p.solo_selected)
}

fn mute_circle(p: &StripParams) -> bool {
    p.mute_group.is_some()
        && (!p.mute_selected || p.mute_edit_active || (p.mute_group_on && !p.mute_global_on))
}

fn solo_circle(p: &StripParams) -> bool {
    p.solo_group.is_some()
        && (!p.solo_selected || p.solo_edit_active || (p.solo_group_on && !p.solo_global_on))
}

fn mute_pause(p: &StripParams) -> bool {
    p.mute_selected && !mute_effective(p) && !p.mute_edit_active
}

fn solo_pause(p: &StripParams) -> bool {
    p.solo_selected && !solo_effective(p) && !p.solo_edit_active
}

pub(crate) fn mute_face_label(p: &StripParams) -> &'static str {
    match p.mute_draft {
        Some(1) => return "M1",
        Some(2) => return "M2",
        Some(3) => return "M3",
        Some(4) => return "M4",
        _ => {}
    }
    if mute_circle(p) {
        "Ⓜ"
    } else {
        "M"
    }
}

pub(crate) fn solo_face_label(p: &StripParams) -> &'static str {
    match p.solo_draft {
        Some(1) => return "S1",
        Some(2) => return "S2",
        Some(3) => return "S3",
        Some(4) => return "S4",
        _ => {}
    }
    if solo_circle(p) {
        "Ⓢ"
    } else {
        "S"
    }
}

/// Circled AND lit: the membership circle shows while an engaged group (or
/// the gated individual selection) holds the channel audibly effective.  A
/// circled-but-unlit member (group OFF) is not bright.
pub(crate) fn mute_circled_bright(p: &StripParams) -> bool {
    mute_circle(p) && mute_effective(p)
}

pub(crate) fn solo_circled_bright(p: &StripParams) -> bool {
    solo_circle(p) && solo_effective(p)
}

/// Whether the Mute button renders lit (active): the effective value is on,
/// or the channel is a pending member of the place being edited (a pressed
/// edit button lights like any other pressed button).
pub(crate) fn mute_button_lit(p: &StripParams) -> bool {
    mute_effective(p) || p.mute_draft.is_some()
}

/// The Solo button's lit state, with the same edit-session rule.
/// In PFL mode the button presents PFL, never the solo draft.
pub(crate) fn solo_button_lit(p: &StripParams) -> bool {
    if p.pfl {
        p.pfl_active
    } else {
        solo_effective(p) || p.solo_draft.is_some()
    }
}

/// One of the two numerical strength readouts.  Text only, in a
/// fixed-width field centred on the cell (the button above).
fn strength_cell<'a>(value: Option<f32>, w: f32, h: f32, scale: f32) -> Element<'a, Message> {
    let label = value.map(strength_text).unwrap_or_default();
    // Reserve the minus slot for positive values so the first digit sits
    // where a negative value's digit sits.
    let label = if label.is_empty() || label.starts_with('-') {
        label
    } else {
        format!(" {label}")
    };
    let field = container(
        text(label)
            .size(theme::TEXT_STRIP_BUTTON * scale)
            .color(theme::text_sec())
            .wrapping(advanced_text::Wrapping::None),
    )
    .width(Length::Fixed(READOUT_FIELD_W * scale))
    .align_x(iced::Alignment::Start);
    container(field)
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .align_x(iced::Alignment::Center)
        .align_y(iced::Alignment::Center)
    .into()
}

/// The lowest reading the readout shows.  The UCX's smallest non-silent
/// power word is `power_dbfs(32)` = -150.5 dBFS (power 31 and below is
/// "below range"), and TotalMix stops at the same place.  Anything lower is
/// the bar's decay tail, not a measurement, and reads as silence.
const READOUT_FLOOR_DB: f32 = -150.5;

fn strength_text(linear: f32) -> String {
    if linear <= 0.0 {
        return "-∞".to_string();
    }
    let db = 20.0 * linear.log10();
    if db < READOUT_FLOOR_DB {
        return "-∞".to_string();
    }
    // Branch on the rounded value so -99.97 dB prints -100, never the
    // six-character -100.0 the unrounded branch produced.
    let rounded = (db * 10.0).round() / 10.0;
    if rounded.abs() >= 100.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    }
}

/// The B1 fader dB readout text.  The integer part is right-aligned in a
/// three-character field, so the decimal point always sits at the same
/// column, centred on the fader slot.  Silence puts the infinity glyph
/// in the units column.
fn db_readout_text(vol: f32) -> String {
    if vol <= 0.0 {
        return " -∞  ".to_string();
    }
    let text = format!("{:.1}", 20.0 * vol.log10());
    match text.split_once('.') {
        Some((int, frac)) => format!("{int:>3}.{frac}"),
        None => format!("{text:>3}  "),
    }
}

/// Empty tab slot: the glyph column is reserved, but no face is drawn.
fn empty_tab<'a>(w: f32, h: f32) -> Element<'a, Message> {
    container(iced::widget::Space::new())
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .style(theme::empty_slot)
        .into()
}

/// Slideout tab: the glyph is centred in its 20 px column, while the face
/// reaches the channel's right edge.
#[allow(clippy::too_many_arguments)]
fn slideout_tab<'a>(
    label: &'static str,
    active: bool,
    lit: bool,
    message: Message,
    scale: f32,
    glyph_w: f32,
    face_w: f32,
    h: f32,
    glyph_size: f32,
) -> Element<'a, Message> {
    let _ = glyph_w;
    let face = container(centered_label_fixed(label, glyph_size * scale))
        .width(Length::Fill)
        .height(Length::Fill);
    button(face)
            .padding(0)
            .width(Length::Fixed(face_w))
            .height(Length::Fixed(h))
            .style(theme::panel_tab(active, lit && !active))
            .on_press(message)
        .into()
}

/// Channel minimize button: glyph centred in its column, face at the edge.
fn minimize_button(
    cid: ChannelId,
    scale: f32,
    glyph_w: f32,
    face_w: f32,
    h: f32,
) -> Element<'static, Message> {
    let _ = glyph_w;
    let face = container(centered_label_fixed("−", theme::TEXT_STRIP_BUTTON * scale))
        .width(Length::Fill)
        .height(Length::Fill);
    button(face)
            .padding(0)
            .width(Length::Fixed(face_w))
            .height(Length::Fixed(h))
            .style(theme::toggle_button(false, theme::ACCENT))
            .on_press(Message::ToggleCollapse(cid))
        .into()
}

/// The right edge of the submix selector's triangle, as an offset
/// from the selector button's left edge: the button's right edge
/// inset by its horizontal padding, where the triangle's container
/// ends. The menu card's left edge aligns here and the card opens
/// to the right (GUI-SPEC §8.1); every host places the card from
/// this one law.
pub fn submix_arrow_right(button_w: f32, scale: f32) -> f32 {
    button_w - theme::SPACE_SM * scale
}

/// The submix selector's menu anchor for a selector whose button
/// stands at `button_left` (in the host's coordinates) with width
/// `button_w`: the card opens at the triangle's right edge and
/// flips to the button's right edge. This widget paints the
/// triangle, so it owns the anchor; hosts pass only the button's
/// span and never recompute the marker's edge.
pub fn submix_menu_anchor(button_left: f32, button_w: f32, scale: f32) -> MenuAnchor {
    MenuAnchor::trailing_edge(
        button_left + submix_arrow_right(button_w, scale),
        button_left + button_w,
    )
}

/// Full-width submix selector: the strip-bottom button showing the
/// selected submix bus. The label stays centred on the channel while
/// the triangle sits at the right edge. Pressing it toggles the
/// central menu card (`widgets::menu`, drawn by `app.rs` over the
/// row) listing the output buses — a downward triangle marks that
/// a menu opens, like every picker face in the GUI.
fn submix_button<'a>(
    cid: ChannelId,
    label: String,
    open: bool,
    scale: f32,
    w: f32,
    h: f32,
) -> Element<'a, Message> {
    let label = container(
        text(label)
            .size(theme::TEXT_SM * scale)
            .wrapping(advanced_text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill);
    let arrow = container(text("\u{25be}").size(theme::TEXT_SM * scale))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::Alignment::End)
        .align_y(iced::Alignment::Center);
    let face = Stack::new()
        .push(label)
        .push(arrow)
        .width(Length::Fill)
        .height(Length::Fill);
    button(face)
            .padding([0.0, theme::SPACE_SM * scale])
            .width(Length::Fixed(w))
            .height(Length::Fixed(h))
            .style(theme::toggle_button(open, theme::ACCENT))
            .on_press(Message::ToggleSubmixMenu(cid))
        .into()
}

/// How long (in canvas-local x, *before* the -90° rotation — i.e. how
/// tall the finished label actually stands once rotated) `rotated_label`
/// reserves for the name — sized for the longest real channel name this
/// app ever shows ("ADAT7/8 PB" and friends), not just the common case,
/// since unlike a plain `text()` widget this canvas has no shrink-to-fit:
/// anything longer than this would silently draw past its own bounds and
/// overlap the Mute button below it.
const ROTATED_LABEL_LEN: f32 = 64.0;

/// A read-only text canvas rotated -90° (reads bottom-to-top) — the
/// collapsed strip's own name label. Confirmed against a live TotalMix
/// screenshot: collapsed buses are narrow enough (see `COLLAPSED_W`'s own
/// doc comment) that a normal horizontal name doesn't fit at all, so
/// TotalMix rotates it instead of truncating or wrapping it. iced's plain
/// `text()` widget has no rotation of its own, hence a small dedicated
/// canvas rather than reusing `centered_label`.
struct RotatedLabel {
    text: String,
    size: f32,
    color: Color,
}

impl<Message> canvas::Program<Message> for RotatedLabel {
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
        let center = frame.center();
        frame.with_save(|frame| {
            frame.translate(Vector::new(center.x, center.y));
            // -90°: in this canvas's clockwise-from-+x, y-down convention
            // (matching `iced_graphics::geometry::path::Arc` and
            // `widgets::knob`'s own `angle_of`), this maps local "reading
            // direction" (+x) to global "up" — i.e. the text climbs the
            // strip bottom-to-top, matching the reference exactly rather
            // than guessed-and-checked.
            frame.rotate(-std::f32::consts::FRAC_PI_2);
            frame.fill_text(canvas::Text {
                content: self.text.clone(),
                position: Point::ORIGIN,
                color: self.color,
                size: self.size.into(),
                align_x: advanced_text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        });
        vec![frame.into_geometry()]
    }
}

fn rotated_label<'a, Msg: 'a + Clone>(
    text: String,
    size: f32,
    scale: f32,
    color: Color,
) -> Element<'a, Msg> {
    Canvas::new(RotatedLabel { text, size, color })
        .width(Length::Fill)
        .height(Length::Fixed(ROTATED_LABEL_LEN * scale))
        .into()
}

/// Full-strip header — just the name (+ type tag), centered, TotalMix-style
/// (see the reference design: no icons in the header at rest). See
/// `collapsed_header_row` for the collapsed strip's own header, which
/// still needs its chevron.
///
/// Double-clicking the name renames the strip (`Message::RenameStart`):
/// while `renaming`, the name is a text field, Enter keeps the typed name
/// and Escape drops it. The name's own `mouse_area` captures its clicks
/// (iced's `mouse_area` captures every press once it has a double-click
/// handler), so it forwards single clicks as `StripClicked` itself; that
/// keeps Ctrl/Shift-click selection working on the name, and stops a
/// double-click there from also collapsing the strip.
fn header_row<'a>(
    cid: ChannelId,
    name: &str,
    name_custom: bool,
    name_color: Color,
    type_tag: Option<(&'static str, Color)>,
    renameable: bool,
    renaming: bool,
    rename_buf: &'a str,
    scale: f32,
) -> Element<'a, Message> {
    let shown_name = if name_custom {
        name
    } else {
        short_label(name)
    };
    if renaming {
        return text_input(shown_name, rename_buf)
            .id(crate::app::RENAME_INPUT_ID)
            .on_input(Message::RenameChanged)
            .on_submit(Message::RenameCommit)
            .style(theme::text_input)
            .size(theme::TEXT_STRIP_NAME * scale)
            .padding([theme::SPACE_TIGHT * scale, theme::SPACE_SM * scale])
            .width(Length::Fill)
            .into();
    }
    // `.wrapping(Wrapping::None)` — without it, a long name ("Instr. 3/4",
    // "ADAT7/8") wraps to two lines partway through the collapse/expand
    // width animation, once the shrinking card gets narrower than the
    // name's natural width, growing the whole strip's *height* for the
    // ~90ms the animation is mid-flight before it settles back down —
    // user report: "pendant que ça se minimise le bus augmente de hauteur
    // un peu." No text in this card is meant to ever wrap (every label
    // here is a single short line by design), so this is a correctness
    // fix for the whole card, not just the header specifically — see the
    // matching `.wrapping(None)` added to every other `text()` in
    // `full_strip` below for the same reason.
    let mut header = row![text(shown_name.to_string())
        .color(name_color)
        .size(theme::TEXT_STRIP_NAME * scale)
        .wrapping(advanced_text::Wrapping::None)]
    .spacing(theme::SPACE_HAIRLINE);
    if let Some((tag, color)) = type_tag {
        header = header.push(
            text(tag)
                .color(color)
                .size(theme::TEXT_XS * scale)
                .wrapping(advanced_text::Wrapping::None),
        );
    }
    let header = mouse_area(header).on_press(Message::StripClicked(cid));
    let header = if renameable {
        header
            .on_double_click(Message::RenameStart(cid))
            .interaction(mouse::Interaction::Text)
    } else {
        header
    };
    let header = if renameable {
        header
    } else {
        header.into()
    };
    container(header)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .align_y(iced::Alignment::Center)
        .into()
}

/// A collapsed strip is a glance-only readout, but per the reference
/// design keeps Mute/Solo live (unlike the fader/pan/route, still traded
/// away for space) — collapsing is for strips you're not actively
/// adjusting the level of, not ones you'd never want to silence in a
/// hurry. Only ever rendered fully settled (see `strip()`'s dispatch), so
/// `w` is always `COLLAPSED_W`, but it's threaded through rather than
/// hardcoded to keep this in lockstep with `full_strip`'s signature.
fn collapsed_strip<'a>(p: StripParams<'a>, w: f32) -> Element<'a, Message> {
    let cid = p.cid;
    let scale = p.scale;
    // The meter, the M/second buttons and the expand button all take
    // their geometry from the full strip's resolved layout (see
    // `collapsed_geometry`): the meter keeps the full strip's y and
    // height, the buttons keep the full strip's size.
    let geo = collapsed_geometry(&strip_layout(&p), scale);
    let btn_h = geo.button_h;
    let second_h = geo.second_h;
    let expand_h = geo.expand_h;

    let mute_paused = mute_pause(&p) && p.mute_draft.is_none();
    let mute_btn = button(centered_master_label(
            mute_face_label(&p),
            if p.mute_draft.is_some() || mute_paused {
                theme::TEXT_XS * scale
            } else {
                theme::TEXT_STRIP_BUTTON * scale
            },
            theme::mute_color(),
            mute_paused,
            true,
        ))
            .width(Length::Fill)
            .height(btn_h)
            .padding(0)
            .style(theme::armed_outline_toggle(
                mute_button_lit(&p),
                mute_paused,
                theme::mute_color(),
            ))
            .on_press(Message::Mute(cid, !p.mute));
    let solo_active = if p.pfl { p.pfl_active } else { p.solo };
    let solo_paused = !p.pfl && solo_pause(&p) && p.solo_draft.is_none();
    let solo_btn = button(centered_master_label(
            if p.pfl { "PFL" } else { solo_face_label(&p) },
            if p.pfl || solo_paused || p.solo_draft.is_some() {
                theme::TEXT_XS * scale
            } else {
                theme::TEXT_STRIP_BUTTON * scale
            },
            theme::solo_color(),
            solo_paused,
            false,
        ))
        .width(Length::Fill)
        .height(second_h)
        .padding(0)
        .style(theme::armed_outline_toggle(
            solo_button_lit(&p),
            solo_paused,
            theme::solo_color(),
        ))
        .on_press(Message::Solo(cid, !solo_active));
    // "+" rather than a chevron — the reference puts the expand trigger
    // at the *bottom* of the collapsed card, not a top corner (which is
    // also where the full strip's own gear/chevron column sits now, at
    // the fader's mid-height on the right — matching that position here
    // would put "expand" somewhere a collapsed card, with no fader, has
    // nothing to anchor to).
    let expand_btn = button(centered_label_fixed("+", theme::TEXT_STRIP_BUTTON * scale))
            .padding(0)
            .width(Length::Fill)
            .height(expand_h)
            .style(theme::toggle_button(false, theme::ACCENT))
            .on_press(Message::ToggleCollapse(cid));

    // Inputs and software playbacks keep S; outputs keep CUE. Both occupy
    // the same second slot, so the collapsed cards stay aligned.
    let cue_btn = button(centered_label_fixed("CUE", theme::TEXT_STRIP_BUTTON * scale))
            .width(Length::Fill)
            .height(second_h)
            .padding(0)
            .style(theme::cue_button(p.cue))
            .on_press(Message::CueChanged(cid, !p.cue));
    let second_slot: Element<'a, Message> = if matches!(cid, ChannelId::Output(_)) {
        match p.speaker_b_link {
            Some(linked) => button(centered_label_fixed("LINK", theme::TEXT_STRIP_BUTTON * scale))
                    .width(Length::Fill)
                    .height(second_h)
                    .padding(0)
                    .style(theme::stereo_button(linked))
                    .on_press(Message::SpeakerBLinked(!linked))
            .into(),
            // No cue capability on this backend: the slot stays empty.
            None if !p.cue_supported => container(iced::widget::Space::new())
                .width(Length::Fill)
                .height(second_h)
                .into(),
            None => cue_btn.into(),
        }
    } else {
        solo_btn.into()
    };
    let rows = column![
        rotated_label(
            if p.name_custom {
                p.name.to_string()
            } else {
                short_label(&p.name).to_string()
            },
            theme::TEXT_STRIP_BUTTON * scale,
            scale,
            if p.mackie_remote {
                theme::MACKIE_NAME
            } else if p.hovered {
                theme::text_primary()
            } else {
                theme::strip_name()
            },
        ),
        iced::widget::Space::new().height(Length::Fixed(geo.spacer_h)),
        mute_btn,
        second_slot,
        container(vu_meter(
            p.meter,
            p.meter2,
            p.meter2_available,
            geo.meter_h,
            scale,
            p.meter_available,
            p.meter_bus.clone().zip(p.meter_slot),
            p.meter_trim,
            if p.active_surface {
                theme::METER_WELL_ACTIVE
            } else {
                theme::METER_WELL
            },
        ))
            .width(Length::Fill)
            .center_x(Length::Fill),
        expand_btn,
    ]
    .spacing(geo.gap)
    .width(Length::Fill)
    .align_x(iced::Alignment::Center);

    let content = container(rows)
        .padding(iced::Padding {
            top: geo.top_pad,
            right: geo.side_pad,
            bottom: 0.0,
            left: geo.side_pad,
        })
        .width(Length::Fill)
        .height(Length::Fixed(STRIP_H * p.scale - geo.submix_h));
    // B2-sized display face: spans the collapsed card exactly like the
    // normal channel's submix selector, but carries no control yet.
    let footer = container(iced::widget::Space::new())
        .style(theme::display_face)
        .width(Length::Fill)
        .height(Length::Fixed(geo.submix_h));
    let card = column![content, footer]
        .width(Length::Fill)
        .height(Length::Fixed(STRIP_H * p.scale));

    mouse_area(
        container(card)
            .style(theme::strip_panel(
                p.hovered,
                p.type_tag.map(|(_, c)| c),
                p.active_surface,
                p.assigned_colour,
            ))
            .width(Length::Fixed(w * p.scale))
            .height(Length::Fixed(STRIP_H * p.scale))
            .clip(true),
    )
    .on_press(Message::StripClicked(cid))
    .on_double_click(Message::ToggleCollapse(cid))
    .on_enter(Message::StripHovered(Some(cid)))
    .on_exit(Message::StripHovered(None))
    .into()
}

/// Picks between the two strip layouts and, while a collapse/expand
/// animation is in flight, the width the outer card should be drawn at
/// this frame. The full (uncollapsed) content is shown not just when
/// resting expanded but for the whole transition in *either* direction —
/// shrinking, it's the thing visibly getting clipped down to
/// `COLLAPSED_W`; growing, it's what's being revealed. Only once a
/// collapse has fully settled does rendering switch to the lighter,
/// control-free `collapsed_strip`.
pub fn strip<'a>(p: StripParams<'a>) -> Element<'a, Message> {
    let now = Instant::now();
    let (w, show_full) = match &p.collapse_anim {
        Some(a) => (a.at(now), a.is_settling(now) || !p.collapsed),
        None => {
            if p.collapsed {
                (COLLAPSED_W, false)
            } else {
                (full_width(p.cid), true)
            }
        }
    };

    if show_full {
        // Mid-transition the full strip is drawn at the tweened
        // width: the row allocates only `w`, and the clip reveals
        // or cuts the full content at that moving right edge. This
        // is what makes the collapse/expand read as motion instead
        // of a one-frame swap at the settled width.
        let settling = p.collapse_anim.is_some_and(|a| a.is_settling(now));
        let scale = p.scale;
        let card_h = strip_layout(&p).card.height;
        let full = full_strip(p);
        if settling {
            container(full)
                .width(Length::Fixed(w * scale))
                .height(Length::Fixed(card_h))
                .align_x(iced::Alignment::Start)
                .align_y(iced::Alignment::Start)
                .clip(true)
                .into()
        } else {
            full
        }
    } else {
        collapsed_strip(p, w)
    }
}

fn full_strip<'a>(p: StripParams<'a>) -> Element<'a, Message> {
    let cid = p.cid;
    let out = p.output_idx;
    let scale = p.scale;
    let kind = match cid {
        ChannelId::Input(_) => ChannelKind::Input,
        ChannelId::Playback(_) => ChannelKind::Playback,
        ChannelId::Output(_) => ChannelKind::Output,
    };
    // A user document that omits the no-FX template still renders the
    // supported shape: fall back to the built-in template for the same id
    // with the document's geometry (see `strip_layout`).
    let layout = strip_layout(&p);
    let card = layout.card;
    let btn_h = layout
        .rect(ElementPlacement::ButtonLeft)
        .map_or(0.0, |rect| rect.height);

    let header = header_row(
        cid,
        &p.name,
        p.name_custom,
        if p.mackie_remote {
            theme::MACKIE_NAME
        } else if p.hovered {
            theme::text_primary()
        } else {
            theme::strip_name()
        },
        p.type_tag,
        p.renameable,
        p.renaming,
        p.rename_buf,
        scale,
    );

    let mute_paused = mute_pause(&p) && p.mute_draft.is_none();
    let mute_btn = button(centered_master_label(
            mute_face_label(&p),
            if p.mute_draft.is_some() || mute_paused {
                theme::TEXT_XS * scale
            } else {
                theme::TEXT_STRIP_BUTTON * scale
            },
            theme::mute_color(),
            mute_paused,
            true,
        ))
            .width(Length::Fill)
            .height(btn_h)
            .padding(0)
            .style(theme::armed_outline_toggle(
                mute_button_lit(&p),
                mute_paused,
                theme::mute_color(),
            ))
            .on_press(Message::Mute(cid, !p.mute));
    let solo_active = if p.pfl { p.pfl_active } else { p.solo };
    let solo_paused = !p.pfl && solo_pause(&p) && p.solo_draft.is_none();
    let solo_btn = button(centered_master_label(
            if p.pfl { "PFL" } else { solo_face_label(&p) },
            if p.pfl || solo_paused || p.solo_draft.is_some() {
                theme::TEXT_XS * scale
            } else {
                theme::TEXT_STRIP_BUTTON * scale
            },
            theme::solo_color(),
            solo_paused,
            false,
        ))
        .width(Length::Fill)
        .height(btn_h)
        .padding(0)
        .style(theme::armed_outline_toggle(
            solo_button_lit(&p),
            solo_paused,
            theme::solo_color(),
        ))
        .on_press(Message::Solo(cid, !solo_active));
    let cue_btn = button(centered_label_fixed("CUE", theme::TEXT_STRIP_BUTTON * scale))
            .width(Length::Fill)
            .height(btn_h)
            .padding(0)
            .style(theme::cue_button(p.cue))
            .on_press(Message::CueChanged(cid, !p.cue))
        .into();
    // Inputs and software playbacks pair M with S. Outputs, including the
    // Control Room channels, pair M with CUE; an output never shows M alone.
    // The assigned Speaker B monitor shows LINK instead of CUE.
    let second_button: Element<'_, Message> = if matches!(cid, ChannelId::Output(_)) {
        match p.speaker_b_link {
            Some(linked) => button(centered_label_fixed("LINK", theme::TEXT_STRIP_BUTTON * scale))
                    .width(Length::Fill)
                    .height(btn_h)
                    .padding(0)
                    .style(theme::stereo_button(linked))
                    .on_press(Message::SpeakerBLinked(!linked))
                    .into(),
            // No cue capability on this backend: the slot stays empty.
            None if !p.cue_supported => container(iced::widget::Space::new())
                .width(Length::Fill)
                .height(btn_h)
                .into(),
            None => cue_btn,
        }
    } else {
        solo_btn.into()
    };

    // Pan sits directly under the header.
    //
    // Outputs get this row too.  On the UC it is a real output balance:
    // the two physical channels carry different 0x1a levels, and the knob
    // is derived from their difference.  Backends without a balance path
    // keep the knob dimmed (the same footprint, so every strip stays the
    // same height).
    let pan_str = pan_text(p.pan);
    let is_output = matches!(cid, ChannelId::Output(_));
    let balance_available = !is_output || p.output_balance_supported;
    let pan_knob = Knob {
        value: if balance_available { p.pan as f32 } else { 0.0 },
        range: (-100.0, 100.0),
        label: if balance_available {
            pan_str
        } else {
            "C".to_string()
        },
        secondary_value: None,
        on_readout_change: None,
        arc_from_center: true,
        truncated_bottom: false,
        level_arc_color: Some(theme::PHANTOM),
        label_color: None,
        interactive: balance_available,
        // One wheel notch = one pan/balance unit.
        wheel_step: Some(0.005),
        db_curve: false,
        log_scale: false,
        modifiers: p.modifiers,
        scale,
        font_scale: scale,
        // The pan/balance readout prints one point below its tier.
        label_pt_delta: -1.0,
        unit: None,
        on_change: if balance_available {
            Box::new(move |v| Message::PanChanged(cid, out, v.round() as i8))
        } else {
            Box::new(|_| unreachable!("balance unavailable suppresses all input"))
        },
        on_reset: if balance_available {
            Box::new(move || Message::PanReset(cid, out))
        } else {
            Box::new(|| unreachable!("balance unavailable suppresses all input"))
        },
    };
    // A linked output without balance support draws the MONO placeholder
    // in the same box instead of an inert knob.
    let pan_element: Element<'_, Message> = if p.mono_placeholder || (is_output && !p.output_balance_supported) {
        container(
                text("MONO")
                    .size(theme::TEXT_XS * scale)
                    .color(theme::text_sec()),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    } else {
        knob(pan_knob).into()
    };
    // 48V/PAD/Sensitivity/Gain all live in the gear flyout now (see
    // `app.rs::settings_popover`), not inline here — keeps every strip's
    // own height fixed regardless of channel type, and matches the route
    // panel's own "opens beside the strip" shape instead of an inline
    // accordion that used to grow/shrink the card itself. Gain used to be
    // the one holdout (a `Knob` placed inside the old Stack-based flyout
    // broke click handling for the whole row), but the flyout isn't a
    // `Stack` anymore — it pushes the row instead of overlaying it — so
    // that failure mode doesn't apply and Gain moved in with the rest.

    let default_vol = p.default_vol;
    let fader_h = layout
        .rect(ElementPlacement::Fader)
        .map_or(0.0, |rect| rect.height);
    let fader_widget = fader(Fader {
        value: p.vol,
        range: p.drag_range.unwrap_or((0.0, 2.0)),
        default_value: default_vol,
        meter: p.meter,
        meter_available: p.meter_available,
        meter2: p.meter2,
        meter2_available: p.meter2_available,
        bus: p.meter_bus.clone().zip(p.meter_slot),
        meter_trim: p.meter_trim,
        height: fader_h,
        top_inset: 0.0,
        show_meter: true,
        fill: theme::fader_fill(p.active_surface),
        slot_w: CHANNEL_SLOT_W,
        meter_bg: if p.active_surface {
            theme::METER_WELL_ACTIVE
        } else {
            theme::METER_WELL
        },
        // The explicit columns below replace the old reserved-right
        // derivation; the strip layout owns the horizontal placement.
        reserved_right: 0.0,
        columns: Some(FaderColumns {
            meter_x: 0.0,
            track_x: 26.0,
        }),
        modifiers: p.modifiers,
        scale,
        show_track: true,
        label: None,
        label_color: theme::text_sec(),
        // Unused: only matters when `show_meter: false` (see its own
        // doc comment) — this strip fader is never that.
        compact_width: 0.0,
        on_press: Box::new(move |v, range| Message::FaderPressed(cid, out, v, range)),
        on_drag: Box::new(move |v| Message::VolumeChanged(cid, out, v)),
        on_release: Box::new(move || Message::RangeCleared(cid)),
        on_reset: Box::new(move || Message::Reset(cid, out, default_vol)),
        on_select: Some(Box::new(move || Message::StripClicked(cid))),
        cap_tint: p.fader_group,
        click_selects: p.fader_select_only,
        cap_select_only: p.fader_cap_only,
    });

    // The four tab slots are fixed.  A slot with no control is still
    // reserved; its face does not extend to the edge.
    let tabs: [Rect; 4] = layout.stack_tabs.map(|(glyph, _)| glyph);
    let faces: [Rect; 4] = layout.stack_tabs.map(|(_, face)| face);
    let trim_open = p.open_flyout == Some(FlyoutKind::Trim);
    let trim_el: Element<'a, Message> = if p.has_trim {
        slideout_tab(
            "T",
            trim_open,
            p.trim < 0.0,
            Message::ToggleFlyout(cid, FlyoutKind::Trim),
            scale,
            tabs[0].width,
            faces[0].width,
            tabs[0].height,
            TAB_GLYPH,
        )
    } else {
        empty_tab(tabs[0].width, tabs[0].height)
    };
    let settings_open = p.open_flyout == Some(FlyoutKind::Settings);
    let gear_el = slideout_tab(
        "⚙",
        settings_open,
        false,
        Message::ToggleFlyout(cid, FlyoutKind::Settings),
        scale,
        tabs[1].width,
        faces[1].width,
        tabs[1].height,
        SETTINGS_GLYPH,
    );
    let eq_open = p.open_flyout == Some(FlyoutKind::Eq);
    let eq_el: Element<'a, Message> = if p.has_eq && p.protocol_features {
        slideout_tab(
            "EQ",
            eq_open,
            p.eq_active,
            Message::ToggleFlyout(cid, FlyoutKind::Eq),
            scale,
            tabs[2].width,
            faces[2].width,
            tabs[2].height,
            TAB_GLYPH,
        )
    } else {
        empty_tab(tabs[2].width, tabs[2].height)
    };
    let dyn_open = p.open_flyout == Some(FlyoutKind::Dynamics);
    let dyn_el: Element<'a, Message> = if p.has_dynamics && p.protocol_features {
        slideout_tab(
            "D",
            dyn_open,
            p.dynamics_active,
            Message::ToggleFlyout(cid, FlyoutKind::Dynamics),
            scale,
            tabs[3].width,
            faces[3].width,
            tabs[3].height,
            TAB_GLYPH,
        )
    } else {
        empty_tab(tabs[3].width, tabs[3].height)
    };
    // The FX fader: send on inputs and playbacks, return on outputs. A thin
    // track beside the main fader, no meter, its own value drag — measured
    // from the TotalMix strip (small cap, no scale of its own).
    // The FX fader: send on inputs and playbacks, return on outputs. A thin
    // track to the right of the main fader, starting at the same height,
    // with a short line under it — orange for a send, green for a return.
    let fx_rect = layout.rect(ElementPlacement::Fx);
    // The canvas fills the layout's FX rect exactly: its width comes
    // from the resolved rect, never a hardcoded copy of the default
    // geometry, so a layout document that changes `fx_w` moves the
    // canvas with the rect instead of leaving it off-centre.
    let fx_w = fx_rect.map_or(0.0, |r| r.width);
    let fx_fader: Option<Element<'a, Message>> = p.fx_level.map(move |db| {
        let value = 10f32.powf(db / 20.0).clamp(0.0, 2.0);
        let inner = fader(Fader {
            value,
            range: (0.0, 1.0),
            default_value: 10f32.powf(-65.0 / 20.0),
            meter: MeterFrame::still(0.0),
            meter_available: false,
            meter2: None,
            meter2_available: false,
            bus: None,
            meter_trim: 0.0,
            // Leaves the T / gear / EQ / D buttons their room at the
            // bottom of the column.
            // 20 % taller than the earlier track: the FX send/return is
            // the only small fader on the strip, and the extra travel
            // matches the main fader's own feel.  Every strip on an FX
            // unit grows by the same amount, so the symbol grid below it
            // keeps its shared height.
            height: fx_rect.map_or(0.0, |r| r.height),
            top_inset: 0.0,
            show_meter: false,
            // Same dark slot as the main fader, but a smaller body.
            fill: match cid {
                ChannelId::Output(_) => theme::mgreen(),
                _ => theme::PHANTOM,
            },
            slot_w: FX_SLOT_W,
            meter_bg: theme::METER_WELL,
            reserved_right: 0.0,
            columns: None,
            modifiers: p.modifiers,
            // A smaller body: the cap and rail scale down with it.
            scale: scale * FX_FADER_SCALE,
            show_track: true,
            label: None,
            label_color: theme::text_sec(),
            // Width chosen so the canvas lands exactly on `fx_w`:
            // the widget multiplies it by `scale * FX_FADER_SCALE`.
            compact_width: if scale > 0.0 {
                fx_w / (scale * FX_FADER_SCALE)
            } else {
                0.0
            },
            on_press: Box::new(move |v, _| fx_message(cid, db_of(v))),
            on_drag: Box::new(move |v| fx_message(cid, db_of(v))),
            on_release: Box::new(move || Message::RangeCleared(cid)),
            on_reset: Box::new(move || fx_message(cid, -65.0)),
            on_select: Some(Box::new(move || Message::StripClicked(cid))),
            cap_tint: None,
            click_selects: p.fader_select_only,
            cap_select_only: false,
        });
        // The fader's own coloured fill says everything; the dark channel
        // behind it is what marks the slot above the cap. The canvas
        // wrapper takes the rect's own width, so the track stays
        // centred on the rect centre for any layout geometry.
        column![container(inner).width(Length::Fixed(fx_w))]
            .align_x(iced::Alignment::Center)
            .into()
    });

    let db_display: Element<'a, Message> = if p.editing {
        text_input("", p.edit_buf)
            .id(crate::app::DB_INPUT_ID)
            .on_input(Message::EditChanged)
            .on_submit(Message::EditCommit)
            .style(theme::text_input)
            .size(theme::TEXT_SM * scale)
            .width(Length::Fixed(
                layout
                    .rect(ElementPlacement::Level)
                    .map_or(0.0, |rect| rect.width),
            ))
            .into()
    } else {
        let initial = if p.vol > 0.0 {
            format!("{:.1}", 20.0 * p.vol.log10())
        } else {
            "-inf".into()
        };
        mouse_area(
            text(db_readout_text(p.vol))
                .color(theme::blend(
                    theme::text_sec(),
                    theme::text_primary(),
                    0.35,
                ))
                .size(theme::TEXT_SM * scale)
                .wrapping(advanced_text::Wrapping::None),
        )
        .on_double_click(Message::EditStart(cid, initial))
        .into()
    };
    let db_display = container(db_display)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);
    // B1: minimize button at the right edge of the dB readout row.
    let collapse_btn = minimize_button(
        cid,
        scale,
        layout
            .rect(ElementPlacement::Minimize)
            .map_or(0.0, |rect| rect.width),
        layout
            .face(ElementPlacement::Minimize)
            .map_or(0.0, |rect| rect.width),
        layout
            .face(ElementPlacement::Minimize)
            .map_or(0.0, |rect| rect.height),
    );
    // B2: full-width submix selector; the flyout opens from the right edge.
    let route_button = layout.rect(ElementPlacement::Submix).map(|rect| {
        submix_button(
            cid,
            p.bus_label.clone(),
            p.submix_menu_open,
            scale,
            rect.width,
            rect.height,
        )
    });

    // Double-click anywhere on the card that isn't already claimed by a
    // specific control (the fader/pan canvases capture their own
    // double-click for reset-to-default, the dB readout for its edit
    // field, buttons for their own press) collapses the strip — a bigger,
    // more discoverable target than the tiny "-" button alone. A plain
    // click selects the strip for editing; Shift+click adds or removes it
    // in the global fader group (see `Message::StripClicked`).
    let left_strength = p.meter_available.then_some(p.readout[0]).flatten();
    let right_strength = p
        .meter2_available
        .then_some(p.readout[1])
        .flatten();
    let mut stack = Stack::new()
        .width(Length::Fixed(card.width))
        .height(Length::Fixed(card.height));
    if let Some(rect) = layout.rect(ElementPlacement::Name) {
        stack = stack.push(pinned(header, rect, card));
    }
    if let Some(rect) = layout.rect(ElementPlacement::Pan) {
        stack = stack.push(pinned(pan_element, rect, card));
    }
    if let Some(rect) = layout.rect(ElementPlacement::ButtonLeft) {
        stack = stack.push(pinned(mute_btn, rect, card));
    }
    if let Some(rect) = layout.rect(ElementPlacement::ButtonRight) {
        stack = stack.push(pinned(second_button, rect, card));
    }
    if let Some(rect) = layout.rect(ElementPlacement::ReadoutLeft) {
        stack = stack.push(pinned(
            strength_cell(left_strength, rect.width, rect.height, scale),
            rect,
            card,
        ));
    }
    if let Some(rect) = layout.rect(ElementPlacement::ReadoutRight) {
        stack = stack.push(pinned(
            strength_cell(right_strength, rect.width, rect.height, scale),
            rect,
            card,
        ));
    }
    if layout.rect(ElementPlacement::Fader).is_some()
        || layout.rect(ElementPlacement::Meter).is_some()
    {
        stack = stack.push(pinned(fader_widget, layout.fader_canvas, card));
    }
    if let (Some(fx), Some(rect)) = (fx_fader, fx_rect) {
        stack = stack.push(pinned(fx, rect, card));
    }
    for (panel, element) in [
        (Panel::Trim, trim_el),
        (Panel::Settings, gear_el),
        (Panel::Eq, eq_el),
        (Panel::Dynamics, dyn_el),
    ] {
        if layout.rect(ElementPlacement::Stack(panel)).is_some() {
            stack = stack.push(pinned(element, faces[panel.stack_index()], card));
        }
    }
    if let Some(rect) = layout.rect(ElementPlacement::Level) {
        stack = stack.push(pinned(db_display, rect, card));
    }
    if let Some(face) = layout.face(ElementPlacement::Minimize) {
        stack = stack.push(pinned(collapse_btn, face, card));
    }
    if let (Some(route), Some(rect)) = (route_button, layout.rect(ElementPlacement::Submix)) {
        stack = stack.push(pinned(route, rect, card));
    }

    mouse_area(
        container(stack)
            .style(theme::strip_panel(
                p.hovered,
                p.type_tag.map(|(_, c)| c),
                p.active_surface,
                p.assigned_colour,
            ))
            .width(Length::Fixed(card.width))
            .height(Length::Fixed(card.height))
            .clip(true),
    )
    .on_press(Message::StripClicked(cid))
    .on_double_click(Message::ToggleCollapse(cid))
    .on_enter(Message::StripHovered(Some(cid)))
    .on_exit(Message::StripHovered(None))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    #[test]
    fn a_dead_meter_reads_silence_not_a_denormal_tail() {
        // The UCX reports down to -150.5 dBFS (its smallest non-silent
        // power word).  Readings below that are the bar's decay tail, which
        // used to print -122.0 and -900.0; the useful range must survive,
        // and magnitudes of 100 dB or more lose the fraction.
        assert_eq!(strength_text(10f32.powf(-150.4 / 20.0)), "-150");
        assert_eq!(strength_text(10f32.powf(-120.0 / 20.0)), "-120");
        assert_eq!(strength_text(10f32.powf(-99.9 / 20.0)), "-99.9");
        // Rounding crosses to the integer form; never "-100.0".
        assert_eq!(strength_text(10f32.powf(-99.97 / 20.0)), "-100");
        assert_eq!(strength_text(10f32.powf(-150.6 / 20.0)), "-∞");
        assert_eq!(strength_text(10f32.powf(-151.0 / 20.0)), "-∞");
        assert_eq!(strength_text(1.0e-40), "-∞");
        assert_eq!(strength_text(0.0), "-∞");
        assert_eq!(strength_text(10f32.powf(-80.0 / 20.0)), "-80.0");
        assert_eq!(strength_text(10f32.powf(-6.0 / 20.0)), "-6.0");
    }

    #[test]
    fn pan_text_pads_to_two_digits() {
        assert_eq!(pan_text(-100), "L100");
        assert_eq!(pan_text(-99), "L99");
        assert_eq!(pan_text(-1), "L01");
        assert_eq!(pan_text(0), "C");
        assert_eq!(pan_text(1), "R01");
        assert_eq!(pan_text(100), "R100");
    }

    #[test]
    fn db_readout_aligns_the_decimal_point() {
        // The decimal point sits at char index 3 for every numeric value.
        for (vol, want) in [
            (1.0f32, "  0.0"),
            (10f32.powf(6.0 / 20.0), "  6.0"),
            (10f32.powf(-6.0 / 20.0), " -6.0"),
            (10f32.powf(-12.3 / 20.0), "-12.3"),
            (10f32.powf(-65.0 / 20.0), "-65.0"),
        ] {
            let text = db_readout_text(vol);
            assert_eq!(text, want);
            assert_eq!(text.find('.'), Some(3), "{text}");
        }
        assert_eq!(db_readout_text(0.0), " -∞  ");
    }

    #[test]
    fn collapsed_rows_line_up_with_the_full_strip_rows() {
        // The collapsed meter starts at the full fader canvas's y
        // with its height, M sits on the button row, S on the
        // readout row below it, and the expand button on the level
        // row — at every zoom and for every channel kind.
        for kind in [ChannelKind::Input, ChannelKind::Playback, ChannelKind::Output] {
            for scale in [1.0f32, 1.5, 2.0] {
                let full = StripLayout::for_kind(kind, scale, Features::default());
                let geo = collapsed_geometry(&full, scale);
                let close =
                    |a: f32, b: f32, what: &str| assert!((a - b).abs() < 1e-4, "{kind:?} x{scale} {what}: {a} vs {b}");
                close(geo.meter_top, full.fader_canvas.y, "meter top");
                close(geo.meter_h, full.fader_canvas.height, "meter h");
                let buttons = full.rect(ElementPlacement::ButtonLeft).expect("buttons");
                close(geo.button_h, buttons.height, "M h");
                close(geo.button_w, buttons.width, "M w");
                let readout = full.rect(ElementPlacement::ReadoutLeft).expect("readout");
                close(geo.second_h, readout.height, "S h");
                // Rendered stack: name, spacer, M, S, meter, expand.
                let mute_top = geo.top_pad
                    + ROTATED_LABEL_LEN * scale
                    + geo.gap
                    + geo.spacer_h
                    + geo.gap;
                close(mute_top, buttons.y, "M top");
                close(mute_top + geo.button_h + geo.gap, readout.y, "S top");
                let meter_top = readout.y + geo.second_h + geo.gap;
                close(meter_top, geo.meter_top, "rendered meter top");
                let level = full.rect(ElementPlacement::Level).expect("level");
                close(
                    geo.meter_top + geo.meter_h + geo.gap,
                    level.y,
                    "expand top",
                );
                close(geo.expand_h, level.height, "expand h");
                // Rendered stack: the content box is fixed at
                // STRIP_H − submix_h and the footer follows with no
                // spacing, so the card bottom is the expand bottom
                // plus the footer height (no gap between them).
                let bottom = level.y + geo.expand_h + geo.submix_h;
                close(bottom, STRIP_H * scale, "card bottom");
            }
        }
    }

    #[test]
    fn collapsed_geometry_follows_custom_layout_metrics() {
        // A layout document that moves the meter also moves the
        // collapsed meter, the buttons and the expand button.
        let mut m = totalcontrol_layout::LayoutMetrics::default();
        m.button_h = 16.0;
        m.readout_h = 20.0;
        m.middle_h = 190.0;
        m.row_gap = 2.0;
        m.submix_h = 22.0;
        let full = StripLayout::for_metrics(ChannelKind::Input, 1.0, Features::default(), &m);
        let geo = collapsed_geometry(&full, 1.0);
        let close = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 1e-4, "{what}: {a} vs {b}");
        close(geo.meter_top, full.fader_canvas.y, "meter top");
        close(geo.meter_h, 190.0, "meter h");
        close(geo.button_h, 16.0, "M h");
        close(geo.second_h, 20.0, "S h");
        // The collapsed footer band follows the layout's submix
        // selector height, not a fixed constant.
        close(geo.submix_h, 22.0, "submix h");
        close(
            geo.submix_h,
            full.rect(ElementPlacement::Submix).expect("submix").height,
            "submix h vs full strip",
        );
        close(geo.gap, 2.0, "row gap");
        let buttons = full.rect(ElementPlacement::ButtonLeft).expect("buttons");
        let mute_top =
            geo.top_pad + ROTATED_LABEL_LEN + geo.gap + geo.spacer_h + geo.gap;
        close(mute_top, buttons.y, "M top");
        let readout = full.rect(ElementPlacement::ReadoutLeft).expect("readout");
        close(mute_top + geo.button_h + geo.gap, readout.y, "S top");
        close(readout.y + geo.second_h + geo.gap, geo.meter_top, "meter top");
    }

    #[test]
    fn preview_visual_tokens_match_the_gui() {
        let visual = totalcontrol_layout::VISUAL;
        assert_eq!(theme::TEXT_STRIP_NAME, visual.name_size);
        assert_eq!(TITLE_H, totalcontrol_layout::NAME_H);
        assert_eq!(TITLE_TOP, totalcontrol_layout::CONTENT_Y);
        assert_eq!(theme::TEXT_STRIP_BUTTON, visual.button_text_size);
        assert_eq!(theme::TEXT_SM, visual.readout_size);
        assert_eq!(theme::TEXT_MICRO, visual.micro_size);
        assert_eq!(SETTINGS_GLYPH, visual.gear_glyph_size);
        let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        close(crate::widgets::fader::CHANNEL_SLOT_W, visual.fader_slot_w);
        close(
            crate::widgets::fader::FX_SLOT_W * crate::widgets::fader::FX_FADER_SCALE,
            visual.fader_slot_w,
        );
        close(crate::widgets::fader::CAP_W, visual.fader_cap_w);
        close(crate::widgets::fader::CAP_H, visual.fader_cap_h);
        close(
            crate::widgets::fader::CAP_W * crate::widgets::fader::FX_FADER_SCALE,
            visual.fx_cap_w,
        );
        close(
            crate::widgets::fader::CAP_H * crate::widgets::fader::FX_FADER_SCALE,
            visual.fx_cap_h,
        );
        close(
            crate::widgets::knob::DIAMETER,
            visual.knob_diameter,
        );
    }

    #[test]
    fn eq_header_row_centres_on_the_title_row_and_the_panel_budget_fits() {
        let close = |a: f32, b: f32, what: &str| {
            assert!((a - b).abs() < 1e-3, "{what}: {a} vs {b}")
        };
        // The header row takes the one slideout button height
        // (BUTTON_H, §2.5), centred on the channel title row.
        close(EQ_HEADER_H, totalcontrol_layout::BUTTON_H, "header height");
        close(
            EQ_TOP + EQ_HEADER_H / 2.0,
            TITLE_TOP + TITLE_H / 2.0,
            "header centre",
        );
        close(
            EQ_TYPE_ROW_H,
            totalcontrol_layout::BUTTON_H,
            "type row height",
        );
        // The plot stands close in the grid (one rule for both
        // slideouts): a tight gap over it and a third of the former
        // plot gap under it, the saved height going to the plot;
        // the knob rows sit tighter still.
        close(EQ_PLOT_TOP_GAP, theme::SPACE_TIGHT, "plot top gap");
        close(
            EQ_PLOT_GAP,
            totalcontrol_layout::SLIDEOUTS.row_gap,
            "plot gap",
        );
        // Successive knob rows step by one full knob box: the
        // truncated boxes touch at the pitch of the full box.
        close(EQ_KNOB_BOX_H + EQ_KNOB_GAP, EQ_KNOB_BOX, "knob-row pitch");
        // The type→gain gap stands wider than the tight gap.
        assert!(EQ_TYPE_GAP > theme::SPACE_TIGHT, "type gap {EQ_TYPE_GAP}");
        close(
            EQ_GAPS_TOTAL,
            EQ_PLOT_TOP_GAP + EQ_TYPE_GAP + EQ_PLOT_GAP + 3.0 * EQ_KNOB_GAP,
            "gaps total",
        );
        // The whole panel budget: header top + header row + six
        // gaps + type row + four knob rows + plot + bottom guard
        // is exactly the strip height — the grid fits its fixed
        // height with nothing left over to scroll.
        close(
            EQ_TOP
                + EQ_HEADER_H
                + EQ_GAPS_TOTAL
                + EQ_TYPE_ROW_H
                + 4.0 * EQ_KNOB_BOX_H
                + (EQ_KNOB_BOX - EQ_KNOB_BOX_H)
                + crate::widgets::eq_plot::PLOT_H
                + theme::FLYOUT_PAD,
            STRIP_H,
            "panel budget",
        );
    }

    #[test]
    fn collapsed_expand_button_sits_on_the_full_strip_b1_line() {
        let full = StripLayout::for_kind(ChannelKind::Input, 1.0, Features::default());
        let geo = collapsed_geometry(&full, 1.0);
        let plus_y = geo.meter_top + geo.meter_h + geo.gap;
        let level = full
            .rect(ElementPlacement::Level)
            .expect("the built-in layout has a level readout");
        assert!((plus_y - level.y).abs() < 1e-4);
        let bottom = plus_y + geo.expand_h + geo.submix_h;
        assert!((bottom - STRIP_H).abs() < 1e-4);
    }

    #[test]
    fn fx_rect_centres_on_the_tab_face_for_custom_geometry() {
        // The runtime reads the same resolved rect the preview
        // draws: with a layout document's geometry the FX rect
        // stays centred on the tab face below it.
        let mut m = totalcontrol_layout::LayoutMetrics::default();
        m.strip_w = 104.0;
        m.content_x = 8.0;
        m.tab_x = 64.0;
        m.tab_w = 18.0;
        m.fx_w = 24.0;
        let l = StripLayout::for_metrics(
            ChannelKind::Input,
            2.0,
            Features {
                fx: true,
                ..Features::default()
            },
            &m,
        );
        let fx = l.rect(ElementPlacement::Fx).expect("fx rect");
        let face = l
            .face(ElementPlacement::Stack(Panel::Trim))
            .expect("tab face");
        assert!((fx.centre_x() - face.centre_x()).abs() < 1e-4);
        assert!((fx.width - 48.0).abs() < 1e-4);
        // The canvas width derivation in `strip()` lands on the rect.
        let compact = fx.width / (2.0 * FX_FADER_SCALE);
        assert!((compact * (2.0 * FX_FADER_SCALE) - fx.width).abs() < 1e-4);
    }

    #[test]
    fn compact_icon_column_leaves_room_for_the_fader_group() {
        let l = StripLayout::for_kind(ChannelKind::Input, 1.0, Features::default());
        assert!(l.fader_canvas.width >= crate::widgets::fader::FADER_GROUP_W);
        assert!(l.fader_canvas.x + l.fader_canvas.width <= l.stack_tabs[0].0.x);
    }

    #[test]
    fn settled_anim_is_never_settling() {
        let a = CollapseAnim { prev: STRIP_W, value: STRIP_W, since: Instant::now() };
        assert!(!a.is_settling(a.since));
        assert!(!a.is_settling(a.since + Duration::from_millis(10)));
    }

    #[test]
    fn transitioning_anim_settles_after_its_width_based_duration() {
        let a = CollapseAnim { prev: STRIP_W, value: COLLAPSED_W, since: Instant::now() };
        let duration = Duration::from_millis(a.duration_ms() as u64);
        assert!(a.is_settling(a.since), "just started — should still be settling");
        assert!(
            a.is_settling(a.since + duration / 2),
            "mid-transition — should still be settling"
        );
        assert!(
            !a.is_settling(a.since + duration + Duration::from_millis(1)),
            "past the width-based window — should have stopped requesting redraws"
        );
    }

    #[test]
    fn at_interpolates_linearly_from_prev_to_value() {
        let a = CollapseAnim { prev: STRIP_W, value: COLLAPSED_W, since: Instant::now() };
        let duration = Duration::from_millis(a.duration_ms() as u64);
        assert_eq!(a.at(a.since), STRIP_W);
        assert_eq!(a.at(a.since + duration), COLLAPSED_W);
        let mid = a.at(a.since + duration / 2);
        let expected_mid = (STRIP_W + COLLAPSED_W) / 2.0;
        assert!(
            (mid - expected_mid).abs() < 0.5,
            "expected ~{expected_mid} at the midpoint, got {mid}"
        );
    }

    #[test]
    fn slideout_speed_does_not_depend_on_panel_width() {
        let small = CollapseAnim { prev: 0.0, value: 180.0, since: Instant::now() };
        let large = CollapseAnim { prev: 0.0, value: 360.0, since: Instant::now() };
        assert!(
            (large.duration_ms() / small.duration_ms() - 2.0).abs() < 1e-4,
            "a panel twice as wide must take twice as long"
        );
    }

    #[test]
    fn the_submix_card_anchor_is_the_triangles_right_edge() {
        // The selector triangle ends at the button's inner right
        // edge (one horizontal padding in from the button's right
        // edge), at every scale; the card opens right from there.
        for scale in [1.0, 1.5, 2.0] {
            let w = STRIP_W * scale;
            let anchor = submix_arrow_right(w, scale);
            assert!(
                (w - anchor - theme::SPACE_SM * scale).abs() < 1e-4,
                "scale {scale}: anchor {anchor} is not one padding inside {w}"
            );
            // The placement anchor built from the button span opens
            // the card at that same edge, in host coordinates.
            let menu_anchor = submix_menu_anchor(40.0, w, scale);
            let p = crate::widgets::menu::place_cards(
                menu_anchor,
                90.0,
                None,
                0.0,
                0.0,
                10_000.0,
            );
            assert!((p.main_left - (40.0 + anchor)).abs() < 1e-4);
        }
    }

    #[test]
    fn a_strip_collapse_tween_is_long_enough_to_see() {
        // The full-to-collapsed move covers ~40 units; at the fixed
        // speed alone it would finish inside one or two frames.
        let a = CollapseAnim { prev: STRIP_W, value: COLLAPSED_W, since: Instant::now() };
        assert!(a.duration_ms() >= COLLAPSE_MIN_MS && a.duration_ms() < 200.0);
        assert!(a.is_settling(a.since + Duration::from_millis(80)));
    }
}
