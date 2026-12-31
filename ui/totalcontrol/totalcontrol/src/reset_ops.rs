//! Reset Mix opcodes as a finite transition table.
//!
//! The host encodes a Reset Mix command as `family * 1000 + selector` and
//! passes the two halves to one handler (`apply_set_body` case 5). The family
//! chooses the matrix, width and monitor pass; the selector chooses the field
//! pass, the link transition and whether the settings table is reset.
//!
//! The rows below are the measured host transitions, not menu labels. The
//! annotated decode is in
//! `docs/rme/totalmix-fx-2.1/TotalMixFX/decompiled/reset_mix_law.c` and
//! `reset_mix_opcodes.c`.
//!
//! Every row is idempotent. Rows on disjoint dimensions commute.

/// The field pass of one reset. Every field pass also writes the four
/// extras (phase, M/S, width and FX send for inputs/playbacks; FX return,
/// phase and Room EQ for outputs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldPass {
    None,
    Range(u16, u16),
}

/// The link transition of one reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkMode {
    Keep,
    /// Every channel split. Playback and output monitor pairs keep their
    /// current link, as the host does.
    Mono,
    /// Every pair joined. The two monitor input pairs keep their current
    /// link.
    Stereo,
    /// Inputs split, playbacks and outputs joined (ADM).
    Admon,
    /// The link value comes from the field pass (Total Reset).
    FromFieldPass,
}

/// The matrix/routing transition of one reset. A routing pass also resets the
/// input and playback width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutingMode {
    Keep,
    /// Clear every input and playback cell. The Main-bus source row is owned
    /// by the monitor pass and is not cleared here.
    ClearCells,
    /// Clear, then build the diagonal playback-to-output routing.
    StraightPlayback,
    /// Clear, then build the diagonal routing and the Main-bus mix.
    StraightPlaybackToMain,
}

/// The output-fader / monitor transition of one reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorMode {
    Keep,
    /// Main Out to the recall level, every other output to 0 dB, pan 0.
    SetOutputVolumes,
    /// Clear the monitor bus and leave every output fader at 0 dB, including
    /// the Main Out. This is the Total Reset w/o Room EQ branch.
    ClearAndZero,
}

/// One Reset Mix opcode.
#[derive(Clone, Copy, Debug)]
pub struct ResetOp {
    pub code: i64,
    pub family: u16,
    pub selector: u16,
    pub field: FieldPass,
    /// Selector 1 and selector 2 run the output Room EQ class pass.
    pub room_eq_class: bool,
    /// Selectors 2 and 8 reset the 64-entry block-3 settings table.
    pub settings_table: bool,
    pub link: LinkMode,
    pub routing: RoutingMode,
    pub monitor: MonitorMode,
    /// Clear the solo bit of every matrix cell.
    pub solos: bool,
}

const fn op(
    code: i64,
    field: FieldPass,
    room_eq_class: bool,
    settings_table: bool,
    link: LinkMode,
    routing: RoutingMode,
    monitor: MonitorMode,
    solos: bool,
) -> ResetOp {
    ResetOp {
        code,
        family: (code / 1000) as u16,
        selector: (code % 1000) as u16,
        field,
        room_eq_class,
        settings_table,
        link,
        routing,
        monitor,
        solos,
    }
}

/// The complete Reset Mix menu table, in the measured transition form.
pub const OPS: &[ResetOp] = &[
    // 1000: clear all submixes. Every input/playback cell, plus width.
    op(
        1000,
        FieldPass::None,
        false,
        false,
        LinkMode::Keep,
        RoutingMode::ClearCells,
        MonitorMode::Keep,
        false,
    ),
    // 2000: straight playback.
    op(
        2000,
        FieldPass::None,
        false,
        false,
        LinkMode::Keep,
        RoutingMode::StraightPlayback,
        MonitorMode::Keep,
        false,
    ),
    // 3000: straight playback with all to Main Out.
    op(
        3000,
        FieldPass::None,
        false,
        false,
        LinkMode::Keep,
        RoutingMode::StraightPlaybackToMain,
        MonitorMode::Keep,
        false,
    ),
    // 4000: set output volumes. Main Out to the recall level, everything
    // else to 0 dB. No channel field and no matrix change.
    op(
        4000,
        FieldPass::None,
        false,
        false,
        LinkMode::Keep,
        RoutingMode::Keep,
        MonitorMode::SetOutputVolumes,
        false,
    ),
    // 1: clear all channel effects, including the output Room EQ class.
    op(
        1,
        FieldPass::Range(0x15, 0x2f),
        true,
        false,
        LinkMode::Keep,
        RoutingMode::Keep,
        MonitorMode::Keep,
        false,
    ),
    // 7: clear channel effects without Room EQ.
    op(
        7,
        FieldPass::Range(0x15, 0x2f),
        false,
        false,
        LinkMode::Keep,
        RoutingMode::Keep,
        MonitorMode::Keep,
        false,
    ),
    // 4: set all channels mono.
    op(
        4,
        FieldPass::None,
        false,
        false,
        LinkMode::Mono,
        RoutingMode::Keep,
        MonitorMode::Keep,
        false,
    ),
    // 5: set all channels stereo.
    op(
        5,
        FieldPass::None,
        false,
        false,
        LinkMode::Stereo,
        RoutingMode::Keep,
        MonitorMode::Keep,
        false,
    ),
    // 6: inputs mono, playbacks and outputs stereo (ADM).
    op(
        6,
        FieldPass::None,
        false,
        false,
        LinkMode::Admon,
        RoutingMode::Keep,
        MonitorMode::Keep,
        false,
    ),
    // 5002: Total Reset.
    op(
        5002,
        FieldPass::Range(0x00, 0x54),
        true,
        true,
        LinkMode::FromFieldPass,
        RoutingMode::StraightPlaybackToMain,
        MonitorMode::SetOutputVolumes,
        true,
    ),
    // 5003: Total Reset without Room EQ. No settings table, no link reset,
    // and every output fader including Main Out is 0 dB.
    op(
        5003,
        FieldPass::Range(0x15, 0x2f),
        false,
        false,
        LinkMode::Keep,
        RoutingMode::StraightPlaybackToMain,
        MonitorMode::ClearAndZero,
        true,
    ),
];

/// Look up one Reset Mix opcode.
pub fn get(code: i64) -> Option<&'static ResetOp> {
    OPS.iter().find(|row| row.code == code)
}
