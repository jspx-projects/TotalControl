//! Color palette shared across the whole GUI.

use iced::gradient::Linear;
use iced::widget::overlay::menu;
use iced::widget::slider::{self, Handle, HandleShape, Rail};
use iced::widget::{button, container, progress_bar};
use iced::{Background, Border, Color, Shadow};
use std::sync::OnceLock;
use totalcontrol_layout::{ColorScheme, PlotStyle as PlotStyleConfig};

// Identity: the app icon is a pure-black tile with a monochrome silver
// mark, so the UI is built from those same three ingredients and nothing
// else - graphite surfaces, silver text, white for anything that is
// "on" (engaged toggles, the current-submix strip, the active nav pill,
// the section ticks). Hue is information, not decoration: green = signal and
// connection, red = clip, amber = attention (solo, simulated/class
// compliant), azure = mute. Before this pass the palette was sampled 1:1
// from RME TotalMix FX (cool blue-gray cards, orange accent, cyan mute,
// see the reference-totalmix-ui-assets memory) and read as a different
// product than the icon on the taskbar.
struct Palette {
    bg_deep: Color,
    fader_slot: Color,
    button_face: Color,
    surface: Color,
    submix_active: Color,
    tab_face: Color,
    border: Color,
    text_primary: Color,
    text_sec: Color,
    knob_face: Color,
    knob_border: Color,
    mute: Color,
    solo: Color,
    cue: Color,
    green: Color,
    yellow: Color,
    red: Color,
}

static PALETTE: OnceLock<Palette> = OnceLock::new();

/// Install the colour scheme from the layout document.  Startup only: styles
/// read the parsed palette through the accessors below.
pub fn install_palette(scheme: ColorScheme) {
    let _ = PALETTE.set(Palette::from(&scheme));
}

fn palette() -> &'static Palette {
    PALETTE.get_or_init(|| Palette::from(&ColorScheme::default()))
}

impl From<&ColorScheme> for Palette {
    fn from(scheme: &ColorScheme) -> Self {
        Self {
            bg_deep: hex(&scheme.surface.app_background),
            fader_slot: hex(&scheme.control.fader_slot),
            button_face: hex(&scheme.control.button_face),
            surface: hex(&scheme.surface.card),
            submix_active: hex(&scheme.surface.card_active),
            tab_face: hex(&scheme.control.tab_face),
            border: hex(&scheme.surface.border),
            text_primary: hex(&scheme.text.primary),
            text_sec: hex(&scheme.text.secondary),
            knob_face: hex(&scheme.control.knob_face),
            knob_border: hex(&scheme.control.knob_border),
            mute: hex(&scheme.accent.mute),
            solo: hex(&scheme.accent.solo),
            cue: hex(&scheme.accent.cue),
            green: hex(&scheme.meter.green),
            yellow: hex(&scheme.meter.yellow),
            red: hex(&scheme.meter.red),
        }
    }
}

/// Parse a `#rrggbb` literal.  The loader validates the document, so the
/// fallback only covers a palette installed before validation.
fn hex(value: &str) -> Color {
    match u32::from_str_radix(value.trim_start_matches('#'), 16) {
        Ok(rgb) => Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8),
        Err(_) => Color::from_rgb8(0, 0, 0),
    }
}

pub fn fader_slot() -> Color {
    palette().fader_slot
}

pub fn button_face() -> Color {
    palette().button_face
}

pub fn surface() -> Color {
    palette().surface
}

/// The one grayed-out appearance of a disabled control. A control is
/// disabled by having no interaction handler (`on_press`, `on_toggle`,
/// `on_input`, `on_select`); iced then reports its `Disabled` status, and
/// every widget style renders that status with this color. Defining the
/// effect here keeps a disabled section looking the same in every dialog.
pub fn disabled_text() -> Color {
    Color { a: 0.4, ..text_sec() }
}

pub fn submix_active() -> Color {
    palette().submix_active
}

pub fn tab_face() -> Color {
    palette().tab_face
}

pub fn border() -> Color {
    palette().border
}

pub fn text_primary() -> Color {
    palette().text_primary
}

pub fn text_sec() -> Color {
    palette().text_sec
}

/// The channel name at the top of a strip at rest: halfway between the
/// secondary and primary text tones, so the name reads brighter than the
/// values around it without taking the full primary tone that hover uses.
pub fn strip_name() -> Color {
    blend(text_sec(), text_primary(), 0.5)
}

pub fn knob_face() -> Color {
    palette().knob_face
}

pub fn knob_border() -> Color {
    palette().knob_border
}

pub fn mute_color() -> Color {
    palette().mute
}

pub fn solo_color() -> Color {
    palette().solo
}

pub fn cue_color() -> Color {
    palette().cue
}

/// Group marks.  Muted on purpose: four fader groups, the mute and solo
/// links and the temporary fader group share one panel and a handful of
/// caps, and they have to stay distinguishable without turning the mixer
/// into a colour chart.
pub fn group_fader(index: usize) -> Color {
    match index {
        0 => Color::from_rgb8(0xb5, 0x6d, 0x6d),
        1 => Color::from_rgb8(0x57, 0x84, 0xb8),
        2 => Color::from_rgb8(0x6f, 0x93, 0x6a),
        _ => Color::from_rgb8(0x8f, 0x74, 0xa3),
    }
}

/// The fader-group colours as they paint the fader caps themselves:
/// [`group_fader`] lifted slightly toward white, because the cap is a
/// small mark on a moving knob and reads dimmer than the same colour
/// on a card cell. The Groups card cells keep [`group_fader`].
pub fn group_fader_mark(index: usize) -> Color {
    match index {
        0 => Color::from_rgb8(0xbe, 0x7f, 0x7f),
        1 => Color::from_rgb8(0x6b, 0x93, 0xc1),
        2 => Color::from_rgb8(0x80, 0xa0, 0x7c),
        _ => Color::from_rgb8(0x9c, 0x85, 0xae),
    }
}

pub fn group_mute() -> Color {
    Color::from_rgb8(0x6f, 0x86, 0x9e)
}

pub fn group_solo() -> Color {
    Color::from_rgb8(0xb0, 0x95, 0x4f)
}

/// The temporary fader group: RME marks its faders yellow. A stored
/// group tint replaces the gold on a channel that belongs to both.
pub fn group_temporary() -> Color {
    Color::from_rgb8(0xc2, 0xae, 0x57)
}

pub fn mgreen() -> Color {
    palette().green
}

pub fn mred() -> Color {
    palette().red
}

pub fn ysim() -> Color {
    palette().yellow
}

/// Band identity in the EQ panel, matching the three columns and their
/// handles in the response plot.
pub fn eq_band() -> [Color; 3] {
    [mred(), mgreen(), mute_color()]
}

/// A band's colour in the EQ slideout, in both states: the band colour
/// while the EQ is enabled, its muted form while bypassed. This is the
/// one place the EQ muting law lives; every consumer — the response
/// plot curve and handles, the knob arcs, the type buttons — takes its
/// band colour from here, so all of them dim identically.
pub fn eq_band_color(band: usize, enabled: bool) -> Color {
    section_color(eq_band()[band.min(2)], enabled)
}

/// The one desaturation law of every slideout section: a section's
/// colour at full strength while the section is on, its muted form
/// while it is off.  Every consumer — knob arcs, plot segments,
/// buttons — takes its section colour through here, so sections
/// dim identically and independently: the Dynamics section follows
/// `Dynamics.on`, the Auto Level section follows
/// `Dynamics.auto_level`, each EQ band follows the EQ enable.
pub fn section_color(color: Color, enabled: bool) -> Color {
    if enabled {
        color
    } else {
        muted(color)
    }
}

/// The compressor's colour (threshold and ratio knobs, the red
/// graph segment above the compressor threshold), dimmed while the
/// Dynamics section is off.
pub fn dyn_comp_color(on: bool) -> Color {
    section_color(mred(), on)
}

/// The expander's colour (threshold and ratio knobs, the green
/// graph segment below the expander threshold), dimmed while the
/// Dynamics section is off.
pub fn dyn_exp_color(on: bool) -> Color {
    section_color(mgreen(), on)
}

/// The Auto Level section's colour (its knobs' arcs), following the
/// independent Auto Level switch, not the Dynamics switch.
pub fn dyn_auto_color(auto_level: bool) -> Color {
    section_color(text_primary(), auto_level)
}

/// The installed plot style configuration (`plot_style` in the
/// layout document): startup only, like the palette. Every
/// slideout graph styles itself from this one config.
static PLOT_STYLE_CFG: OnceLock<PlotStyleConfig> = OnceLock::new();

/// Install the plot style from the layout document, beside the
/// palette (`install_palette`).
pub fn install_plot_style(config: PlotStyleConfig) {
    let _ = PLOT_STYLE_CFG.set(config);
}

fn plot_style_cfg() -> &'static PlotStyleConfig {
    PLOT_STYLE_CFG.get_or_init(PlotStyleConfig::default)
}

/// The alpha of a colour while its section is off: the
/// `desaturated_alpha` of the plot style config, the one
/// desaturation percentage of `section_color`/`muted`.
pub fn desaturated_alpha() -> f32 {
    plot_style_cfg().desaturated_alpha
}

/// The central plot style: the one configuration of every slideout
/// graph's graphical area — its background, grid, reference line,
/// curve and label treatment — read from the `plot_style` section
/// of the layout document (`totalcontrol_layout::PlotStyle`), the
/// theming surface of the whole mixer. The EQ response plot and
/// the Dynamics amplitude graph take their styling from here and
/// nowhere else, and a future slideout plot (Room EQ) takes the
/// same style by taking this struct: one config, so every
/// graphical area matches by construction and a style change
/// lands everywhere at once. Widths and the top margin are
/// scale-1 values; callers multiply by their plot scale. Curve
/// colours are not part of the style: the band and segment
/// colours live in the palette (`colors` in the document) and
/// take the one desaturation law (`section_color`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotStyle {
    /// The graph area's background, filled over the whole area.
    pub background: Color,
    /// The grid lines' colour.
    pub grid: Color,
    /// The reference line under the curve (the EQ plot's 0 dB
    /// line, the Dynamics plot's unity diagonal).
    pub reference: Color,
    /// The readings inside the plot (axis readings, the bypass
    /// word).
    pub label_color: Color,
    /// The grid width, scale 1.
    pub grid_width: f32,
    /// The curve width, scale 1.
    pub curve_width: f32,
    /// The top margin over the graph area, scale 1.
    pub top_margin: f32,
    /// The readings' text size, scale 1.
    pub label_size: f32,
}

/// The central plot style (`PlotStyle`), resolved from the
/// installed `plot_style` config: colours parsed from the
/// document, widths and sizes as saved there.
pub fn plot_style() -> PlotStyle {
    let cfg = plot_style_cfg();
    PlotStyle {
        background: hex(&cfg.background),
        grid: hex(&cfg.grid),
        reference: hex(&cfg.reference),
        label_color: hex(&cfg.label_color),
        grid_width: cfg.grid_width,
        curve_width: cfg.curve_width,
        top_margin: cfg.top_margin,
        label_size: cfg.label_size,
    }
}

/// A band's colour as *text* (the type buttons and their dropdown):
/// the same muting law, one step gentler, so the words stay readable
/// while bypassed. Fills and arcs take `eq_band_color`; text takes
/// this.
pub fn eq_band_text_color(band: usize, enabled: bool) -> Color {
    let color = eq_band()[band.min(2)];
    if enabled {
        color
    } else {
        Color { a: 0.7, ..color }
    }
}

pub fn bg_deep() -> Color {
    palette().bg_deep
}

/// Hover surface for controls and strips.
pub const SURFACE_HI: Color = Color::from_rgb8(0x2d, 0x2e, 0x33);
/// Name tint of a channel under Mackie Control remote control — TotalMix
/// turns the name field brown for the channels in the remote's window.
pub const MACKIE_NAME: Color = Color::from_rgb8(0xc4, 0x8a, 0x5a);
/// The assigned strip colours of the Channel Layout dialog
/// (CONTROLLER-SPEC §9.1), by index; index 0 is `white (default)` and
/// renders in the default appearance, so it has no colour here.
pub const ASSIGNED_COLOUR_NAMES: [&str; 8] = [
    "white (default)",
    "grey",
    "orange",
    "red",
    "blue",
    "green",
    "yellow",
    "pink",
];

/// The colour an index of [`ASSIGNED_COLOUR_NAMES`] paints, or `None`
/// for the default appearance.
pub fn assigned_colour(index: u8) -> Option<Color> {
    Some(match index {
        1 => Color::from_rgb8(0x8a, 0x8d, 0x93),
        2 => Color::from_rgb8(0xd9, 0x7a, 0x2b),
        3 => Color::from_rgb8(0xc4, 0x3a, 0x3a),
        4 => Color::from_rgb8(0x3a, 0x6d, 0xc4),
        5 => Color::from_rgb8(0x3f, 0x9e, 0x4d),
        6 => Color::from_rgb8(0xd9, 0xc4, 0x2b),
        7 => Color::from_rgb8(0xd9, 0x6d, 0xa8),
        _ => return None,
    })
}
/// VU well on a normal strip: one shade below `surface()`, not a black cut-out.
pub const METER_WELL: Color = Color::from_rgb8(0x1e, 0x1f, 0x23);
/// VU well on an active input/playback strip: one shade below
/// `submix_active()`.
pub const METER_WELL_ACTIVE: Color = Color::from_rgb8(0x33, 0x34, 0x3a);
/// Slideout-tab face on hover: lighter than the open face, still darker
/// than the channel surface.
pub const TAB_FACE_HOVER: Color = Color::from_rgb8(0x22, 0x23, 0x28);
/// VU scale labels: one step below the primary text tone.
pub const VU_LABEL: Color = Color::from_rgb8(0xd5, 0xd6, 0xda);
/// "Engaged": every lit toggle, the section ticks, the active nav pill.
pub const ACCENT: Color = Color::from_rgb8(0xf2, 0xf3, 0xf5);
/// Quiet selected fill (menu highlight, text selection, the lit side of
/// a sidebar switch): a graphite step, not a hue.
pub const ACCENT_DIM: Color = Color::from_rgb8(0x37, 0x38, 0x3e);
/// Fader cap and rail silver, from the icon's highlight: the brightest
/// neutral in the chrome.
pub const FADER: Color = Color::from_rgb8(0xc9, 0xcb, 0xd1);

/// The muted form of a thin (scale-less) fader's coloured fill: the
/// colour blended toward the secondary text gray by one fixed step,
/// so every thin fader — strip FX sends and returns, the FX panel's
/// volume sliders — is muted in the same manner, whatever hue it
/// carries. The main channel fader's fill keeps `fader_fill`.
pub fn muted_fader_fill(color: Color) -> Color {
    blend(color, text_sec(), 0.45)
}

/// The filled part of a channel fader slot: the card blended a step toward
/// the cap, so it stays visible on both the normal and the active surface.
pub fn fader_fill(active_surface: bool) -> Color {
    let base = if active_surface {
        submix_active()
    } else {
        surface()
    };
    blend(base, FADER, 0.12)
}
/// 48V uses its own orange so phantom power is distinct from the
/// white "engaged" toggles around it.
pub const PHANTOM: Color = Color::from_rgb8(0xff, 0x9f, 0x43);
pub const GCONN: Color = Color::from_rgb8(0x3d, 0xd6, 0x8c);

/// Knob-rim colours: a shade under the button accents, so the arc reads as a
/// colour against a dark strip instead of washing out next to the value text.
pub const KNOB_BLUE: Color = Color::from_rgb8(0x2f, 0x7a, 0xc4);
pub const KNOB_GREEN: Color = Color::from_rgb8(0x2f, 0xa8, 0x6e);
/// FX knob arcs while their effect is off: a lighter gray that still
/// shows the value, so the blue/green colour appears only when the
/// effect is selected.
pub const FX_OFF_ARC: Color = Color::from_rgb8(0x8f, 0x95, 0xa1);
/// Text on an engaged (white) toggle and on the active nav pill: the
/// near-black of the tile behind the mark.
pub const ON_ACTIVE: Color = Color::from_rgb8(0x10, 0x10, 0x12);

// ── Type scale ───────────────────────────────────────────────────
// Every text element in the app maps to one of these six tiers rather
// than a one-off pixel value chosen per call site — before this there
// were eight near-random sizes (6.5, 8, 9, 10, 11, 12, 13, 20) with no
// clear reason two of them (8 vs 9, 11 vs 12) were ever different.
//
// These are the sizes at `ui_scale == 1.0` — bumped up from the original
// pass (11px body text read as small for a desktop app) so the default,
// unscaled UI is already comfortable; `ui_scale` (see `SCALE_DEFAULT`)
// only moves off 1.0 when the window is too narrow/wide to fit the
// widest strip row at that baseline.

/// Canvas-drawn ruler tick labels on the fader — the smallest legible
/// size, only used where the fader canvas has no room for anything
/// bigger.
pub const TEXT_MICRO: f32 = 8.0;
/// Tertiary annotations: type tags, the pan L/R/C label,
/// matrix-view row/column labels.
pub const TEXT_XS: f32 = 10.0;
/// Buttons and compact controls: 48V/PAD, the dB edit input, and the
/// strip's numeric readouts (the M1 strength cells, the dB readout
/// under the fader and the submix selector label).
pub const TEXT_SM: f32 = 11.0;
/// The strip's master-button labels: `M`/`S`/`CUE`/`LINK` on the
/// strips, the collapse and expand glyphs, the global `M`/`S`/`F`
/// masters and the groups-card buttons. One definition for every
/// master button, so they all grow and shrink together.
pub const TEXT_STRIP_BUTTON: f32 = 12.0;
/// Default body text: section headers, top-bar labels,
/// pick lists, and the sidebar's device-chip model name (originally
/// sized a tier up for emphasis, but that read as too big for the
/// sidebar's dense 210px column — dropped back down to this tier).
pub const TEXT_MD: f32 = 13.0;
/// The channel name at the top of a strip, one point above the body
/// tier.
pub const TEXT_STRIP_NAME: f32 = 14.0;
/// One size for menu items and dialog text, matching the Control Room
/// Settings dialog.
pub const TEXT_DIALOG: f32 = 16.0;
/// The menu dialog's fixed text size (GUI-SPEC §16.11.1): slightly
/// below `TEXT_DIALOG`, never scaled with the mixer. The menu dialog
/// defines the standard settings-dialog text size.
pub const TEXT_MENU: f32 = 14.0;
/// The "TotalControl" wordmark.
pub const TEXT_XL: f32 = 22.0;

/// Adaptive UI scale — derived from the window height and the mixer
/// row mode (see `mixer_fit_scale`) so the mixer always fills the
/// available vertical space. There is no manual zoom. Multiplied into
/// every text size and widget dimension — see `TotalControl::ui_scale`.
/// `SCALE_DEFAULT` is the fallback before the first window-size event;
/// `MIN`/`MAX` bound how far the fit math is allowed to shrink/grow it.
pub const SCALE_DEFAULT: f32 = 1.0;
/// Bounds for the derived UI scale: a readability floor (below it the
/// mixer rows scroll vertically) and a ceiling at the layout preview's
/// maximum, where the strips are already very large.
pub const SCALE_MIN: f32 = 0.375;
pub const SCALE_MAX: f32 = 3.0;

// ── Corner radius scale ─────────────────────────────────────────────
// Same idea as the type scale: before this, `panel` used 7 and `chip`
// used 6 with no reason they were ever different — just whatever felt
// fine in isolation when each was written.

/// The section-header accent tick - barely-there rounding on a thin bar.
pub const RADIUS_XS: f32 = 3.0;
/// Every interactive control: buttons, text inputs, pick lists/menus, the
/// scrollbar scroller.
pub const RADIUS_SM: f32 = 6.0;
/// Container chrome: strip cards (`panel`) and top-bar groups (`chip`).
pub const RADIUS_MD: f32 = 10.0;

// ── Spacing scale ────────────────────────────────────────────────────
// Same consolidation for `.spacing()`/`.padding()` call sites — before
// this there were eleven near-arbitrary values (1, 2, 3, 4, 5, 6, 8, 10,
// 12, 14, 16) scattered across app.rs/strip.rs/matrix.rs with no shared
// vocabulary. Values are the *smallest* unit of a given role, not a
// strict multiplier progression — the goal is a short, named list callers
// can pick from, not a formula.

/// Between rows stacked tightly inside one strip's control stack (header
/// → M/S → 48V/PAD → fader → dB → pan) and between a pan dot and its
/// label — these read as one continuous unit, not separate rows.
pub const SPACE_HAIRLINE: f32 = 1.0;
/// Standard layout gap between a knob box and its label.  The knob widget
/// adds its own transparent margin, so the visible gap is slightly larger.
pub const KNOB_LABEL_GAP: f32 = SPACE_HAIRLINE;
/// Between closely related inline siblings: a channel name and its type
/// tag, the M/S button pair, a matrix cell grid, the MIXER/MATRIX toggle.
pub const SPACE_TIGHT: f32 = 2.0;
/// Small control padding — e.g. the top-bar view-toggle buttons.
pub const SPACE_SM: f32 = 4.0;
/// Strip card padding, strip-to-strip gaps, a chip's internal row
/// spacing.
pub const SPACE_MD: f32 = 6.0;
/// Minimum gap between an inline slideout's absolute edge and its
/// contents.  Slightly wider than `SPACE_MD` so labels and focus rings
/// never touch the panel edge.
pub const FLYOUT_PAD: f32 = 8.0;
/// Section-level spacing: the gap between HARDWARE INPUTS / SOFTWARE
/// PLAYBACK / HARDWARE OUTPUTS blocks, a section header's own row.
pub const SPACE_LG: f32 = 8.0;
/// Container-level padding: a chip's horizontal padding, the mixer/matrix
/// view's outer padding.
pub const SPACE_XL: f32 = 12.0;
/// The top bar's outer padding and the gap between its identity/nav/
/// session groups.
pub const SPACE_XXL: f32 = 16.0;
/// The gap between two stacks of a menu column (GUI-SPEC §16.11.1),
/// and the margin a tabbed page keeps inside its backing.
pub const SPACE_XXXL: f32 = 24.0;

/// The top bar's height at scale 1. The sidebar's title row is laid out
/// against it (`sidebar::title_row`), so the two read as one header line.
pub const TOP_BAR_H: f32 = 48.0;

/// A slideout card that visually merges with the active tab on its left.
/// No border: the tab background and the panel background are the same
/// surface, and the panel overlaps the strip's right padding by the tab's
/// width offset.  The outer surface still separates it from the window.
pub fn panel_attached(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        // Invisible border (same colour as the background) but the radius
        // still shapes the surface, giving the slideout the channel strips'
        // rounded top corners without drawing a line at the tab join.
        border: Border {
            color: surface(),
            width: 1.0,
            radius: RADIUS_MD.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

pub fn panel(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_MD.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The inert dark face at the foot of a collapsed strip.  It uses the
/// normal button face and shape so future footer content has a defined
/// surface without adding a control today.
pub fn display_face(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(button_face())),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..container::Style::default()
    }
}

/// A reserved but currently inactive tab slot.
pub fn empty_slot(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: None,
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..container::Style::default()
    }
}

/// A thin horizontal separator rule (the settings slideout's zone
/// lines, GUI-SPEC §4): a one-pixel bar in the border colour,
/// drawn across the panel content width.
pub fn separator_line(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(border())),
        ..container::Style::default()
    }
}

/// The FX column's header band: the panel surface lifted one step, so the
/// effect name and its on switch read as that panel's title bar. TotalMix
/// draws the same three-step relationship inside one FX panel — lightest
/// header, darker controls, mid-tone tail.
pub fn fx_header(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(SURFACE_HI)),
        text_color: Some(text_primary()),
        ..container::Style::default()
    }
}

/// The FX column's controls band, recessed a step below its header so the
/// knobs sit in a well rather than on the same surface as the title.
pub fn fx_controls(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(blend(surface(), bg_deep(), 0.45))),
        text_color: Some(text_primary()),
        ..container::Style::default()
    }
}

/// A slideout section band: the panel surface lifted one step
/// (`SURFACE_HI`, the FX header's step), so a secondary section
/// row — the EQ low-cut row, the Dynamics Auto Level row — reads
/// as its own section against the panel behind it, the same
/// lighter step the Reverb panel's tail band takes against its
/// recessed controls band.
pub fn section_band(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(SURFACE_HI)),
        ..container::Style::default()
    }
}

pub fn overload(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(mred())),
        ..container::Style::default()
    }
}

pub fn fx_meter(_theme: &iced::Theme) -> progress_bar::Style {
    progress_bar::Style {
        background: Background::Color(bg_deep()),
        bar: Background::Color(mgreen()),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
    }
}

/// A floating dialog card: the same graphite surface as `panel`, plus a
/// drop shadow so it reads as raised above the window instead of drawn
/// into it. First user: the About modal (`about::about_modal`).
pub fn dialog(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            color: border(),
            width: MENU_DIALOG_OUTLINE,
            radius: RADIUS_MD.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow {
            color: Color {
                a: 0.55,
                ..Color::BLACK
            },
            offset: iced::Vector::new(0.0, 10.0),
            blur_radius: 30.0,
        },
        snap: false,
    }
}

/// Linear-interpolates `base` toward `tint` by `amount` (0 = pure `base`,
/// 1 = pure `tint`), keeping `base`'s own alpha — used to tint a strip
/// card just enough to read as "this channel's category" at a glance
/// without making the card itself look like a colored badge.
pub(crate) fn blend(base: Color, tint: Color, amount: f32) -> Color {
    Color {
        r: base.r + (tint.r - base.r) * amount,
        g: base.g + (tint.g - base.g) * amount,
        b: base.b + (tint.b - base.b) * amount,
        a: base.a,
    }
}

/// How strongly a strip's `tint` (its channel type's own color — the same
/// one already used for its type-tag badge) is blended into the card
/// background. Subtle on purpose: enough to sort channel types apart at a
/// glance in a long scrolled row, not so much it reads as a colored
/// button the way the type tag itself does.
///
/// 2026-10-20: down from `0.10`. At that strength one row read as three
/// differently-colored products (brown INST, violet ADAT, teal PB); the
/// section headers already sort the strips, and the type tag still carries
/// its color, so the card only needs the faintest hint.
const STRIP_TINT_AMOUNT: f32 = 0.03;

/// A strip's card — same as `panel`, with a background nudged toward the
/// channel type's own colour when `tint` is given (the same colour as its
/// type-tag badge), so a long row of strips sorts into visual groups before
/// you even read the labels.
///
/// There is deliberately no selected-channel border: TotalMix marks only the
/// current submix (the brighter `active_surface`) and leaves the edit target
/// undecorated. The front panel and a remote show their own selection.
///
/// Plain `container::Style` closures don't get a `Status` the way `button`'s
/// do, so the hover state is tracked explicitly (`TotalControl::hovered_strip`,
/// driven by `mouse_area::on_enter`/`on_exit` in `widgets/strip.rs`).
pub fn strip_panel(
    hovered: bool,
    tint: Option<Color>,
    active_surface: bool,
    assigned: Option<Color>,
) -> impl Fn(&iced::Theme) -> container::Style {
    move |theme| {
        let base = panel(theme);
        let base = match tint {
            Some(t) => container::Style {
                background: Some(Background::Color(blend(surface(), t, STRIP_TINT_AMOUNT))),
                ..base
            },
            None => base,
        };
        // The selected hardware-output/submix strip sits one step lighter
        // than every other strip (TotalMix makes the current submix
        // obvious the same way).  It is a background cue of its own; the
        // edit target carries no border.
        let base = if active_surface {
            container::Style {
                background: Some(Background::Color(submix_active())),
                border: Border {
                    color: blend(border(), FADER, 0.35),
                    ..base.border
                },
                ..base
            }
        } else {
            base
        };
        // An assigned strip colour (Channel Layout dialog) tints the
        // whole card end to end, over the active-surface tone: the
        // reference paints the entire strip in the assigned colour.
        // The blend stays a little under the name colour's strength so
        // the card reads as a tint, not a solid block.
        let base = match assigned {
            Some(a) => container::Style {
                background: Some(Background::Color(blend(surface(), a, 0.38))),
                ..base
            },
            None => base,
        };
        if hovered {
            container::Style {
                border: Border {
                    color: FADER,
                    width: 1.0,
                    ..base.border
                },
                shadow: Shadow {
                    color: Color { a: 0.12, ..ACCENT },
                    offset: iced::Vector::new(0.0, 0.0),
                    blur_radius: 10.0,
                },
                ..base
            }
        } else {
            base
        }
    }
}

/// A flat `bg_deep()` read as an undifferentiated slab under the strip
/// cards. A barely-there top-to-bottom falloff (a few percent of white
/// blended in at the top, gone entirely by the bottom) reads as soft
/// ambient light instead — the same trick most DAW backgrounds use — without
/// the gradient itself ever being something you'd consciously notice.
pub fn root(_theme: &iced::Theme) -> container::Style {
    // `Radians::to_distance` subtracts another `FRAC_PI_2` internally
    // before turning this into a direction vector (its `0` is "to top",
    // matching CSS's `linear-gradient()` angle convention) — `PI`, not
    // `FRAC_PI_2`, is what actually points top-to-bottom. Verified against
    // `iced_core::angle::Radians::to_distance` source directly, not guessed
    // — a `FRAC_PI_2` first attempt rendered as a (barely visible,
    // near-flat) *horizontal* gradient instead.
    let gradient = Linear::new(std::f32::consts::PI)
        .add_stop(0.0, blend(bg_deep(), Color::WHITE, 0.035))
        .add_stop(1.0, bg_deep());
    container::Style {
        background: Some(Background::from(gradient)),
        text_color: Some(text_primary()),
        ..container::Style::default()
    }
}

/// Slightly darker than `surface()` (the strip-card background) — previously
/// identical, which flattened the top bar and the mixer strips into one
/// undifferentiated slab. Receding it toward `bg_deep()` reads as a frame the
/// strip cards sit in front of, without introducing a third named color.
pub fn top_bar(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(blend(surface(), bg_deep(), 0.45))),
        text_color: Some(text_primary()),
        ..container::Style::default()
    }
}

/// A small square toggle button (M / S / 48V / PAD) that lights up `active_color`
/// when `active` — with a soft glow to sell the "lit" look — and responds to
/// hover when inactive so it reads as clickable before you ever press it.
/// How much a `Pressed` button's background darkens versus its resting
/// `Hovered` look — the two used to render identically, so a click gave
/// no tactile "it went down" feedback, just the same hover state held a
/// little longer.
const PRESS_DARKEN: f32 = 0.30;

pub fn toggle_button(
    active: bool,
    active_color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    armed_toggle_button(active, false, active_color)
}

/// Control Room value slider: a white rail and handle, matching the
/// neutral control chrome rather than the coloured strip controls.
pub fn db_slider(
    _theme: &iced::Theme,
    _status: slider::Status,
) -> slider::Style {
    let fill = Background::Color(text_primary());
    // The channel recedes: the filled part is a mid gray, well below
    // the white handle.
    let rail_fill = Background::Color(blend(text_primary(), bg_deep(), 0.55));
    slider::Style {
        rail: Rail {
            // The empty part is the same near-black slot as a channel
            // fader; the filled part is a dim gray and the handle
            // carries the white chrome.
            backgrounds: (Background::Color(bg_deep()), rail_fill),
            width: 6.0,
            border: Border {
                color: bg_deep(),
                width: 0.0,
                radius: RADIUS_SM.into(),
            },
        },
        handle: Handle {
            shape: HandleShape::Circle { radius: 8.0 },
            background: fill,
            border_width: 0.0,
            border_color: text_primary(),
        },
    }
}

/// Shared outline switch: when engaged the text and border take `color`
/// while the face stays dark, so it reads as a state outline rather than a
/// filled pill. The border is drawn over the button's outer edge (the
/// quad snaps to the pixel grid), never around the button outside its
/// bounds: an outline must not make the button larger than its
/// neighbours.
fn outline_toggle(
    active: bool,
    color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);
        let mut background = if hovered { SURFACE_HI } else { button_face() };
        if pressed {
            background = blend(background, Color::BLACK, PRESS_DARKEN);
        }
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if matches!(status, button::Status::Disabled) {
                disabled_text()
            } else if active {
                color
            } else {
                text_sec()
            },
            border: Border {
                color: if active {
                    color
                } else if hovered {
                    FADER
                } else {
                    border()
                },
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// The 48 V switch is an outline, not a filled button: when engaged the
/// border and label turn orange, while the face stays dark.  This keeps
/// phantom power distinct without making a bright block in the strip.
pub fn phantom_button(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    outline_toggle(active, PHANTOM)
}

/// Phase is an outline switch, not a filled toggle: when engaged the text
/// and border turn green while the face stays dark, so a phase-inverted
/// channel reads as a signal-state warning rather than another bright pill.
pub fn phase_button(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    outline_toggle(active, mgreen())
}

/// The STEREO link switch uses the same orange outline as the 48 V switch
/// when the pair is engaged.
pub fn stereo_button(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    outline_toggle(active, PHANTOM)
}

/// The outline switch in an arbitrary engaged colour: the stereo
/// button's face (dark face, coloured outline and label while engaged,
/// no fill) for switches whose colour is not the stereo orange. Every
/// slideout on/off button takes this face (GUI-SPEC §2.2).
pub fn outline_button(
    active: bool,
    color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    outline_toggle(active, color)
}

/// The Control Strip masters (Mute, Solo/PFL, Fader): the same outline
/// switch as the stereo button, in the colour of the channel control they
/// stand for, with a muted version of that hue while the master is off.
pub fn master_button(
    active: bool,
    color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);
        let mut background = if hovered { SURFACE_HI } else { button_face() };
        if pressed {
            background = blend(background, Color::BLACK, PRESS_DARKEN);
        }
        let idle = muted(color);
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if active { color } else { idle },
            border: Border {
                color: if active { color } else { idle },
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// A dim version of a UI colour, for an idle master's outline and mark.
pub fn muted(color: Color) -> Color {
    Color {
        a: desaturated_alpha(),
        ..color
    }
}

/// CUE uses the same outline language as Stereo, in green.
pub fn cue_button(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    outline_toggle(active, cue_color())
}

/// `stereo_button` with a locked form.  A Control Room channel's pair is
/// always stereo, so its control is permanently engaged and not pressable;
/// the locked style ignores the disabled state so the orange outline and
/// label stay lit instead of dimming.
pub fn stereo_button_state(
    active: bool,
    locked: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    let engaged = outline_toggle(active, PHANTOM);
    move |theme, status| {
        engaged(
            theme,
            if locked {
                button::Status::Active
            } else {
                status
            },
        )
    }
}

/// A bare glyph button for the strip's settings gear.  It keeps the
/// original button's hit area and size but drops the filled pill, border
/// and shadow, so the gear reads as an icon rather than a labelled control.
/// An icon-only tab (Settings / Trim / EQ).  When its slideout is open the
/// glyph sits on the same dark surface as the panel, so the tab reads as
/// attached to the panel on its right.  `lit` keeps a non-open state (EQ
/// enabled, Trim non-zero) visible as an orange glyph without the box.
/// Hover brightens the glyph; it never borrows the orange.
pub fn panel_tab(active: bool, lit: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        // At rest the tab is only its glyph.  Hover gives it a light face;
        // an open panel keeps the darker face that reaches the strip edge.
        let background = if hovered {
            Some(Background::Color(TAB_FACE_HOVER))
        } else if active {
            Some(Background::Color(tab_face()))
        } else {
            None
        };
        button::Style {
            background,
            // Orange means "active setting", not "hovered" or "open".
            text_color: if lit {
                PHANTOM
            } else if hovered || active {
                text_primary()
            } else {
                text_sec()
            },
            // No border: the active tab's surface must merge with the
            // borderless attached panel it opens.
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        }
    }
}


/// `toggle_button` with a third, "armed" state: off right now, but set to
/// come back. A channel's M (or S) whose mute (solo) the sidebar's Mute
/// (Solo) master has switched off shows it, TotalMix-style, so the
/// channels a press on the master will restore stay visible: the button's
/// own color, dimmed, as a tinted outline rather than a fill. `armed` is
/// ignored while `active`.
pub fn armed_toggle_button(
    active: bool,
    armed: bool,
    active_color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        if armed && !active {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let mut background = blend(bg_deep(), active_color, if hovered { 0.28 } else { 0.18 });
            if matches!(status, button::Status::Pressed) {
                background = blend(background, Color::BLACK, PRESS_DARKEN);
            }
            return button::Style {
                background: Some(Background::Color(background)),
                text_color: blend(text_sec(), active_color, 0.65),
                border: Border {
                    color: blend(border(), active_color, 0.6),
                    width: 1.0,
                    radius: RADIUS_SM.into(),
                },
                shadow: Shadow::default(),
                snap: false,
            };
        }
        plain_toggle(active, active_color, theme, status)
    }
}

/// The channel M/S/CUE family: an engaged button is an outline like the
/// Stereo switch, not a filled pill.  `armed` keeps the dim tint used when
/// a sidebar master has switched the function off.
pub fn armed_outline_toggle(
    active: bool,
    armed: bool,
    active_color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    let outline = outline_toggle(active, active_color);
    move |theme, status| {
        if armed && !active {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let mut background =
                blend(button_face(), active_color, if hovered { 0.28 } else { 0.18 });
            if matches!(status, button::Status::Pressed) {
                background = blend(background, Color::BLACK, PRESS_DARKEN);
            }
            return button::Style {
                background: Some(Background::Color(background)),
                text_color: blend(text_sec(), active_color, 0.65),
                border: Border {
                    color: blend(border(), active_color, 0.6),
                    width: 1.0,
                    radius: RADIUS_SM.into(),
                },
                shadow: Shadow::default(),
                snap: false,
            };
        }
        outline(theme, status)
    }
}

/// The sidebar master face in three states, as in TotalMix: while
/// suspended (`paused`) the dim tint with the pause mark; while engaged
/// with members acting (`has_members`) the bright outline of the Stereo
/// switch, with no fill; while engaged with an empty set the dimmed
/// outline in the same hue. The bright outline is brighter than the
/// paused state.
pub fn master_toggle(
    paused: bool,
    has_members: bool,
    active_color: Color,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        if paused {
            return armed_outline_toggle(false, true, active_color)(theme, status);
        }
        if has_members {
            // The lit letter and edge sit a little above the plain
            // outline colour, lightened toward white.
            const MASTER_BRIGHTEN: f32 = 0.10;
            let bright = blend(active_color, Color::WHITE, MASTER_BRIGHTEN);
            return outline_toggle(true, bright)(theme, status);
        }
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);
        let mut background = if hovered { SURFACE_HI } else { button_face() };
        if pressed {
            background = blend(background, Color::BLACK, PRESS_DARKEN);
        }
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if matches!(status, button::Status::Disabled) {
                disabled_text()
            } else {
                blend(text_sec(), active_color, 0.65)
            },
            border: Border {
                color: blend(border(), active_color, 0.6),
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

fn plain_toggle(
    active: bool,
    active_color: Color,
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let pressed = matches!(status, button::Status::Pressed);

    let mut background = if active {
        active_color
    } else if hovered {
        SURFACE_HI
    } else {
        button_face()
    };
    if pressed {
        background = blend(background, Color::BLACK, PRESS_DARKEN);
    }
    let border_color = if active {
        active_color
    } else if hovered {
        FADER
    } else {
        border()
    };
    let shadow = if active {
        Shadow {
            color: Color {
                a: if pressed { 0.25 } else { 0.45 },
                ..active_color
            },
            offset: iced::Vector::new(0.0, 0.0),
            blur_radius: if pressed { 3.0 } else { 6.0 },
        }
    } else {
        Shadow::default()
    };

    button::Style {
        background: Some(Background::Color(background)),
        // A button with no `on_press` at all is `Disabled` in iced: same
        // box, same place, dimmed label. Two things ride on that here —
        // the skeleton `F` in the sidebar's M/S/F row, and every control
        // the attached device cannot drive (the class-compliant
        // personality has no RME-protocol features). Before this they
        // rendered as live toggles that simply never lit.
        text_color: if matches!(status, button::Status::Disabled) {
            disabled_text()
        } else if active {
            ON_ACTIVE
        } else {
            text_sec()
        },
        border: Border {
            color: border_color,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        shadow,
        snap: false,
    }
}

/// The QUICK/MIXER/MATRIX view switch in the top bar, the app's primary
/// navigation: the active tab is the icon's own white pill with the
/// tile's near-black label, inactive tabs stay flat text until hovered.
/// It is the same `ACCENT`/`ON_ACTIVE` pair every engaged toggle uses,
/// so "this is the active view" reads in the same language as "this
/// switch is on".
pub fn tab_toggle(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);
        let background = if active {
            if pressed {
                blend(ACCENT, Color::BLACK, PRESS_DARKEN)
            } else {
                ACCENT
            }
        } else if pressed {
            // The resting/hover states here are SURFACE_HI/TRANSPARENT, and
            // TRANSPARENT has nothing for `blend` toward black to darken -
            // give the inactive tab its own distinct, visible press color
            // instead of falling through to "looks like hover held longer."
            Color {
                a: 0.35,
                ..ACCENT_DIM
            }
        } else if hovered {
            SURFACE_HI
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if active { ON_ACTIVE } else { text_sec() },
            border: Border {
                radius: RADIUS_SM.into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// One tab of a settings tab strip, as in the tray settings window
/// (`totalcontrol-settings`): the selected tab has the page's own
/// surface and a square bottom edge, so it joins the page below.
/// An unselected tab is a darker face with a visible outline.
/// Menu dialogs use this strip, not `tab_toggle` (GUI-SPEC §16.11).
pub fn settings_tab(
    selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = if selected {
            surface()
        } else if hovered {
            blend(tab_face(), surface(), 0.45)
        } else {
            tab_face()
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if selected || hovered {
                text_primary()
            } else {
                text_sec()
            },
            border: Border {
                color: if selected { surface() } else { border() },
                width: 1.0,
                radius: iced::border::Radius {
                    top_left: RADIUS_MD,
                    top_right: RADIUS_MD,
                    bottom_left: 0.0,
                    bottom_right: 0.0,
                },
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// The outline width of a menu dialog card. A dialog body that
/// fills its card to the edges paints over the outline, so the
/// card insets its body by this width and the outline stands
/// clear on all four sides. Two pixels, not the panel's one: the
/// card stands centred at a fractional position, where a 1 px
/// border anti-aliases away, corners first.
pub const MENU_DIALOG_OUTLINE: f32 = 2.0;

/// The standard distance a dialog's footer actions stand from the
/// card's right and bottom edges. The standard settings dialogs
/// get it from their card padding (`centered_dialog`). A menu
/// dialog card insets its body only by `MENU_DIALOG_OUTLINE`, so a
/// menu dialog footer adds this guard itself.
pub const DIALOG_EDGE_PAD: f32 = SPACE_XL;

/// The vertical space above a section heading after the first heading
/// in a settings dialog column (GUI-SPEC §16.11, level 3). The first
/// heading carries no extra space.
pub const DIALOG_SECTION_GAP: f32 = SPACE_XL;

/// The vertical space above a subsection heading inside a section,
/// such as a definition group heading. Smaller than
/// `DIALOG_SECTION_GAP`.
pub const DIALOG_SUBSECTION_GAP: f32 = SPACE_LG;

/// The vertical space between rows inside one section of a settings
/// dialog.
pub const DIALOG_ROW_GAP: f32 = SPACE_MD;

/// The dialog text sizes offered in TotalControl settings (points).
/// One value drives every settings dialog (GUI-SPEC §16.11.1).
pub const DIALOG_TEXT_SIZES: [f32; 7] = [12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0];

/// The default settings-dialog text size in points.
pub const DIALOG_TEXT_DEFAULT: f32 = 14.0;

/// Clamp a stored dialog text size to the offered sizes: the nearest
/// offered size, or the default when the value is not finite.
pub fn dialog_text_size(value: f32) -> f32 {
    if !value.is_finite() {
        return DIALOG_TEXT_DEFAULT;
    }
    DIALOG_TEXT_SIZES
        .iter()
        .copied()
        .min_by_key(|size| ((*size - value).abs() * 100.0) as i32)
        .unwrap_or(DIALOG_TEXT_DEFAULT)
}

/// Settings-dialog spacing as multiples of the dialog text size
/// (GUI-SPEC §16.11, levels 3-4). 1.5 lines above a section heading
/// (never above the first), 0.1 lines below it, half a line above
/// a subsection heading (never above the first in a section), and
/// half a line between rows. The larger space sits above the
/// heading so the heading is visually identified with its section.
/// A section heading renders at the dialog text size, so these
/// multiples are with respect to the heading's point size.
pub const DIALOG_SECTION_GAP_EM: f32 = 1.5;
pub const DIALOG_SECTION_BELOW_EM: f32 = 0.15;
pub const DIALOG_SUBSECTION_GAP_EM: f32 = 0.5;
pub const DIALOG_ROW_GAP_EM: f32 = 0.5;

/// The gap between two stacks, as a multiple of the dialog text
/// size (GUI-SPEC §16.11.1). 24 px at the 14 pt default.
pub const DIALOG_STACK_GAP_EM: f32 = 24.0 / 14.0;

/// The listbox chrome beyond the longest entry, as multiples of the
/// dialog text size (GUI-SPEC §16.11.1): left padding, the handle
/// zone and right padding. The closed listbox width is the longest
/// entry plus this chrome; there is no other minimum width.
pub const DIALOG_PICK_PAD_EM: f32 = 0.5;
pub const DIALOG_PICK_HANDLE_EM: f32 = 1.0;
pub const DIALOG_PICK_CHROME_EM: f32 = 2.0 * DIALOG_PICK_PAD_EM + DIALOG_PICK_HANDLE_EM;

/// The listbox chrome width in px at dialog text size `ts`.
pub fn dialog_pick_chrome(text_size: f32) -> f32 {
    DIALOG_PICK_CHROME_EM * text_size
}

/// The card of a menu dialog: the deep background with a thin
/// gray outline around the whole tabbed area. The gray surface
/// stands only in the header band on top (`menu_header`); the
/// backing's black border around the page reaches the card
/// edges at the sides and the bottom (GUI-SPEC §16.11).
pub fn menu_dialog_card(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg_deep())),
        border: Border {
            color: border(),
            width: MENU_DIALOG_OUTLINE,
            radius: RADIUS_MD.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow {
            color: Color {
                a: 0.35,
                ..Color::BLACK
            },
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        snap: false,
    }
}

/// The dark backing a settings tab strip rests on: the deep
/// background, forming the black border around the page. The
/// strip and the page stand on it, so the selected tab (page
/// surface) joins the page visibly and an unselected tab
/// (darker face, outline) reads against it. A menu dialog whose
/// own card already uses the page surface needs this backing;
/// without it the selected tab and the page disappear into the
/// card (GUI-SPEC §16.11).
pub fn tabbed_backing(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg_deep())),
        // Bottom corners rounded concentric with the dialog card
        // outline, so the square backing corner cannot paint over
        // the outline arc.
        border: Border {
            radius: iced::border::Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_left: RADIUS_MD - MENU_DIALOG_OUTLINE,
                bottom_right: RADIUS_MD - MENU_DIALOG_OUTLINE,
            },
            ..Border::default()
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The gray header band on top of a menu dialog: the page
/// surface with the card's top corners rounded. The dialog name
/// stands centred in it (GUI-SPEC §16.11).
pub fn menu_header(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            // Concentric with the dialog card outline arc.
            radius: iced::border::Radius {
                top_left: RADIUS_MD - MENU_DIALOG_OUTLINE,
                top_right: RADIUS_MD - MENU_DIALOG_OUTLINE,
                bottom_left: 0.0,
                bottom_right: 0.0,
            },
            ..Border::default()
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The page below a settings tab strip: the same surface as the
/// selected tab, with the bottom corners rounded instead of square.
pub fn tabbed_page(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            color: surface(),
            width: 0.0,
            radius: iced::border::Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_left: RADIUS_MD,
                bottom_right: RADIUS_MD,
            },
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The page-colour generic area above a tab strip: the page surface
/// the selected top tab joins, square-cornered, standing over the
/// black backing of the strip below it (GUI-SPEC §16.10).
pub fn tabbed_header(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
        ..Default::default()
    }
}

/// One cell of a 2-way segmented switch (`sidebar::segmented_row`).
///
/// The option the switch currently points at gets a raised graphite fill
/// (`ACCENT_DIM` plus a `FADER` border), not `toggle_button`'s
/// full-strength `ACCENT` plus glow: a switch resting on one of its sides
/// must not look as "engaged" as a channel that really is muted, or
/// neither state carries meaning. Only what is actually *on* takes a
/// state color (the mute azure, solo amber, a group link's white) while
/// switch positions stay in the graphite family.
///
/// A fixed pair (`routing: submix`) renders as `segment_button(true)` with
/// no `on_press` on either side and is still drawn lit, unlike
/// `toggle_button`'s disabled look, which stays flat regardless of state.
pub fn segment_button(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);

        let background = if active {
            SURFACE_HI
        } else if hovered {
            surface()
        } else {
            button_face()
        };
        let border_color = if active || hovered { FADER } else { border() };

        button::Style {
            background: Some(Background::Color(if pressed {
                blend(background, Color::BLACK, PRESS_DARKEN)
            } else {
                background
            })),
            text_color: if active { text_primary() } else { text_sec() },
            border: Border {
                color: border_color,
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// The shared track of a joined 2-way switch (`sidebar::segmented_row`):
/// one recessed rounded body that both cells sit inside, so the pair
/// reads as a single control with a sliding thumb instead of two
/// unrelated pills.
pub fn segment_track(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg_deep())),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..container::Style::default()
    }
}

/// One cell inside a `segment_track`: the lit side is a raised graphite
/// thumb, the other is bare text on the track that only gains a fill
/// under the cursor. Same semantics as `segment_button` (a position, not
/// an "on" state), minus the per-cell outline the track now provides.
pub fn segment_cell(active: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let pressed = matches!(status, button::Status::Pressed);
        let background = if active {
            SURFACE_HI
        } else if hovered {
            surface()
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(if pressed {
                blend(background, Color::BLACK, PRESS_DARKEN)
            } else {
                background
            })),
            // A side with no `on_press` is inert: dimmed like every other
            // disabled control, so a switch that cannot act does not look
            // like one that just did nothing.
            text_color: match (status, active) {
                (button::Status::Disabled, _) => disabled_text(),
                (_, true) => text_primary(),
                (_, false) => text_sec(),
            },
            border: Border {
                color: if active { border() } else { Color::TRANSPARENT },
                width: 1.0,
                radius: (RADIUS_SM - 2.0).into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

pub fn plain_button(_theme: &iced::Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Pressed => blend(SURFACE_HI, Color::BLACK, PRESS_DARKEN),
        button::Status::Hovered => SURFACE_HI,
        _ => surface(),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: text_primary(),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// A collapsible section header (`sidebar::panel_header`): no fill at all,
/// even under the cursor, since a hover box around a whole header row
/// would outweigh the panel it heads. Hover only brightens the chevron;
/// the tick, label and rule keep their own colors.
pub fn header_button(_theme: &iced::Theme, status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => text_primary(),
            _ => text_sec(),
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The sidebar's device chip as a button: the `chip` look at rest, the
/// field-style ring under the cursor and while the popover it opens is up.
pub fn chip_button(open: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = match status {
            button::Status::Pressed => blend(button_face(), Color::BLACK, PRESS_DARKEN),
            button::Status::Hovered => blend(button_face(), SURFACE_HI, 0.5),
            _ => button_face(),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: text_primary(),
            border: Border {
                // Open (the settings window stands on this chip's tab)
                // lights the border orange, like the Control Room
                // settings cell; hover alone only brightens it.
                color: if open {
                    PHANTOM
                } else if hovered {
                    FADER
                } else {
                    border()
                },
                width: 1.0,
                radius: RADIUS_MD.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// A flat, textual button: no box at rest, brightening to `SURFACE_HI`
/// under the cursor.
///
/// For secondary actions and utilities (a panel's "store", its "−"/"+")
/// that were previously the same bordered box as a real control.
/// In a 210px column that added up to nothing but boxes, and a row of
/// equally-sized boxes carries no information about which of them matters.
///
/// `Disabled` (a button with no `on_press`, e.g. "store" with no slot
/// selected) drops to a quarter-opacity label: the flat look has no border
/// to gray out, so that is what keeps an inert action from reading as
/// "click me".
pub fn ghost_button(_theme: &iced::Theme, status: button::Status) -> button::Style {
    let (background, text_color) = match status {
        button::Status::Pressed => (
            Background::Color(blend(surface(), Color::BLACK, PRESS_DARKEN)),
            text_primary(),
        ),
        button::Status::Hovered => (Background::Color(SURFACE_HI), text_primary()),
        button::Status::Disabled => (
            Background::Color(Color::TRANSPARENT),
            disabled_text(),
        ),
        _ => (Background::Color(Color::TRANSPARENT), text_primary()),
    };
    button::Style {
        background: Some(background),
        text_color,
        border: Border {
            radius: RADIUS_SM.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// One menu item's face (`widgets::menu`): the single hover and
/// selected law for every menu in the app. A hovered item lights a
/// step brighter than the shared ghost hover — the pointer's item
/// is unmistakable inside a card. A selected (active) item takes a
/// desaturated accent face — light, but greyed toward the surface,
/// so it marks the selection without shouting over the hovered
/// item beside it. An item's own text colour (a band colour, say)
/// still overrides the text colour here.
pub fn menu_item_button(
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        // Hover always wins, at the same brightness for every item:
        // a hovered expandable (or selected) item reads exactly as
        // bright as any other hovered item, never brighter. The
        // selected face shows only while the item is not hovered.
        let (background, text_color) = match status {
            button::Status::Hovered => (
                Background::Color(blend(SURFACE_HI, Color::WHITE, 0.07)),
                text_primary(),
            ),
            button::Status::Pressed => (
                Background::Color(blend(SURFACE_HI, Color::BLACK, PRESS_DARKEN)),
                text_primary(),
            ),
            button::Status::Disabled => {
                (Background::Color(Color::TRANSPARENT), disabled_text())
            }
            _ if active => (
                Background::Color(blend(ACCENT, SURFACE_HI, 0.30)),
                ON_ACTIVE,
            ),
            _ => (Background::Color(Color::TRANSPARENT), text_primary()),
        };
        button::Style {
            background: Some(background),
            text_color,
            border: Border {
                radius: RADIUS_SM.into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// The Undo/Redo pair: a persistent slot-like face, like the mixer's
/// snapshot buttons, so the pair always reads as buttons rather than bare
/// text. Available carries the snapshot's selected surface (`SURFACE_HI`),
/// a little lighter than the resting button so an available control reads
/// as engaged; unavailable a step darker, recessed toward the app
/// background. The label carries the "lit" signal: primary text when
/// available, the shared disabled gray when not. Press darkens.
pub fn undo_redo_button(available: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let pressed = matches!(status, button::Status::Pressed);
        let background = if available {
            // The lit face is the snapshot slot's selected surface: a
            // little lighter than the resting button so an available
            // Undo/Redo reads as an engaged control (GUI-SPEC §1).
            SURFACE_HI
        } else {
            blend(button_face(), bg_deep(), 0.5)
        };
        button::Style {
            background: Some(Background::Color(if pressed {
                blend(background, Color::BLACK, PRESS_DARKEN)
            } else {
                background
            })),
            text_color: if available {
                text_primary()
            } else {
                disabled_text()
            },
            border: Border {
                color: if available {
                    border()
                } else {
                    blend(border(), bg_deep(), 0.5)
                },
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// A button of a menu dialog: the listbox outline, so the button
/// reads as a button before it is pressed (GUI-SPEC §16.11). The
/// border is the pick list's border (`border()`, 1 px, `RADIUS_SM`);
/// hover and press take the pick list's hover border. A disabled
/// button keeps the outline in the disabled colour.
pub fn menu_button(_theme: &iced::Theme, status: button::Status) -> button::Style {
    let (background, text_color, border_color) = match status {
        button::Status::Pressed => (
            Background::Color(blend(surface(), Color::BLACK, PRESS_DARKEN)),
            text_primary(),
            FADER,
        ),
        button::Status::Hovered => (
            Background::Color(surface()),
            text_primary(),
            FADER,
        ),
        button::Status::Disabled => (
            Background::Color(surface()),
            disabled_text(),
            disabled_text(),
        ),
        _ => (
            Background::Color(surface()),
            text_primary(),
            border(),
        ),
    };
    button::Style {
        background: Some(background),
        text_color,
        border: Border {
            color: border_color,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// The small white tick to the left of a section header label.
pub fn accent_bar(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(ACCENT)),
        border: Border {
            radius: RADIUS_XS.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// The always-present scrollbar channel face: the border colour the
/// overlay bars paint their tracks in. Used for the Control Room's
/// inert band, which carries no thumb.
/// A recessed group container — used to visually cluster related top-bar
/// controls (e.g. the scene name/save/load trio) against the flatter
/// top-bar background.
/// Background used when a knob label is deliberately overlapped with the
/// unused bottom margin of its knob.
pub fn label_backdrop(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            color: Color { a: 0.0, ..surface() },
            width: 0.0,
            radius: 2.0.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

pub fn chip(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg_deep())),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_MD.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

pub fn text_input(
    _theme: &iced::Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    use iced::widget::text_input::Status;
    let border_color = match status {
        Status::Focused { .. } => ACCENT,
        _ => border(),
    };
    // A read-only field (no `on_input`) belongs to a disabled settings
    // section: its value reads muted, like the other grayed-out controls.
    let value = match status {
        Status::Disabled => text_sec(),
        _ => text_primary(),
    };
    iced::widget::text_input::Style {
        background: Background::Color(surface()),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        icon: text_sec(),
        placeholder: text_sec(),
        value,
        selection: ACCENT_DIM,
    }
}

/// Checkbox style from the shared palette. A checkbox without
/// `on_toggle` is `Disabled` and reads grayed out — the single effect
/// defined by `disabled_text` (GUI spec §1.1).
pub fn checkbox(
    _theme: &iced::Theme,
    status: iced::widget::checkbox::Status,
) -> iced::widget::checkbox::Style {
    use iced::widget::checkbox::Status;
    let disabled = matches!(status, Status::Disabled { .. });
    let hovered = matches!(status, Status::Hovered { .. });
    iced::widget::checkbox::Style {
        background: Background::Color(if hovered && !disabled {
            SURFACE_HI
        } else {
            surface()
        }),
        icon_color: if disabled { disabled_text() } else { ACCENT },
        border: Border {
            // The unchecked box needs a contrasting outline; the dialog
            // surface and the default border are too close in value.
            color: if disabled { disabled_text() } else { text_sec() },
            width: 1.5,
            radius: RADIUS_SM.into(),
        },
        text_color: Some(if disabled {
            disabled_text()
        } else {
            text_primary()
        }),
    }
}

/// Radio style from the shared palette. iced radios have no disabled
/// status; a disabled section renders its choices as muted text instead
/// (see `widgets::dialog::radio_choice`).
pub fn radio(
    _theme: &iced::Theme,
    status: iced::widget::radio::Status,
) -> iced::widget::radio::Style {
    use iced::widget::radio::Status;
    let selected = match status {
        Status::Active { is_selected } | Status::Hovered { is_selected } => is_selected,
    };
    iced::widget::radio::Style {
        background: Background::Color(surface()),
        dot_color: if selected { ACCENT } else { text_sec() },
        border_width: 1.0,
        border_color: border(),
        text_color: Some(text_primary()),
    }
}

pub fn pick_list(
    _theme: &iced::Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    use iced::widget::pick_list::Status;
    let border_color = match status {
        Status::Opened { .. } | Status::Hovered => FADER,
        Status::Active => border(),
    };
    iced::widget::pick_list::Style {
        text_color: text_primary(),
        placeholder_color: text_sec(),
        handle_color: text_sec(),
        background: Background::Color(surface()),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
    }
}

/// The same pick list surface with the selected label hidden: the Settings
/// panel draws its own centred label on top, so long values can clip
/// symmetrically without running under the handle.
pub fn pick_list_no_text(
    theme: &iced::Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    let mut style = pick_list(theme, status);
    style.text_color = Color::TRANSPARENT;
    style
}

/// A pick list whose selected text is shown in the pending (orange) color,
/// used while a device rate switch has not yet been accepted by the unit.
pub fn pick_list_pending(
    theme: &iced::Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    let mut style = pick_list(theme, status);
    style.text_color = ysim();
    style
}

/// The pick-list surface as a read-only field: a grayed control keeps the
/// field shape (surface, border, radius) but opens no menu. Used for a value
/// an external owner controls (GUI spec §3.3, gray-when-owned).
pub fn grayed_field(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface())),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..container::Style::default()
    }
}

/// The width of the thin scrollbar's rail and scroller. A scrollable reserves
/// this much horizontal space when the scrollbar appears, so a fixed-width
/// panel must add it to its width to keep the content's right edge clear.
pub const THIN_SCROLLBAR_WIDTH: f32 = 6.0;

/// The default 10px scrollbar/scroller reads chunky next to everything
/// else we've thinned down — 4px is still comfortably grabbable but looks
/// modern rather than like default browser chrome.
pub fn thin_scrollbar() -> iced::widget::scrollable::Scrollbar {
    iced::widget::scrollable::Scrollbar::new()
        .width(THIN_SCROLLBAR_WIDTH)
        .scroller_width(THIN_SCROLLBAR_WIDTH)
        // A defined spacing makes the scrollable reserve room for the bar;
        // with None it reserves nothing and the bar overlays the content.
        .spacing(0)
}

/// A scrollbar with no visible rail or scroller.  Slideout panels use it so
/// a wheel can still reach clipped content at extreme zoom without ever
/// drawing a scrollbar inside the panel.
pub fn hidden_scrollbar() -> iced::widget::scrollable::Scrollbar {
    iced::widget::scrollable::Scrollbar::new()
        .width(0)
        .scroller_width(0)
}

/// A thin, minimal scrollbar rail — the scroller brightens on hover/drag
/// instead of the default Iced chrome, matching the rest of the app.
pub fn scrollable(
    _theme: &iced::Theme,
    status: iced::widget::scrollable::Status,
) -> iced::widget::scrollable::Style {
    use iced::widget::scrollable::{AutoScroll, Rail, Scroller, Status};

    let (h_active, v_active) = match status {
        Status::Active { .. } => (false, false),
        Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
            ..
        } => (
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
        ),
        Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
            ..
        } => (
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
        ),
    };

    let rail = |active: bool| Rail {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border::default(),
        scroller: Scroller {
            background: Background::Color(if active {
                FADER
            } else {
                // Visible at rest: the window scrollbars stand at the
                // border between the windows and must read there.
                blend(border(), FADER, 0.45)
            }),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Border::default()
            },
        },
    };

    iced::widget::scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail(v_active),
        horizontal_rail: rail(h_active),
        gap: None,
        auto_scroll: AutoScroll {
            background: Background::Color(surface()),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: text_primary(),
        },
    }
}

/// The container face of the definition-dialog listbox menu
/// (GUI-SPEC §16.11.1): the same surface and outline as the stock
/// pick-list menu (`menu`).
pub fn dialog_pick_menu(_theme: &iced::Theme) -> container::Style {
    container::Style {
        // A menu is never transparent.
        background: Some(Background::Color(Color { a: 1.0, ..surface() })),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        text_color: Some(text_primary()),
        shadow: Shadow::default(),
        snap: false,
    }
}

pub fn menu(_theme: &iced::Theme) -> menu::Style {
    menu::Style {
        // A menu is never transparent.
        background: Background::Color(Color { a: 1.0, ..surface() }),
        border: Border {
            color: border(),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        text_color: text_primary(),
        selected_text_color: text_primary(),
        selected_background: Background::Color(ACCENT_DIM),
        shadow: Shadow::default(),
    }
}
