//! Reset as a semantic action table.
//!
//! The measured Reset Mix opcodes are in [`crate::reset_ops`].  This module
//! turns each opcode into an ordered action with a semantic scope and a
//! postcondition.  The executor runs the steps; the postcondition is checked
//! from the device after the action.
//!
//! The steps are the same transitions the measured table describes.  The
//! table here is authored, not derived, so a change to the measured law must
//! update both tables; [`tests::the_action_table_covers_the_measured_ops`]
//! catches drift.

use crate::reset_ops::{LinkMode, MonitorMode, RoutingMode};

/// The semantic scope of a reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetScope {
    /// Matrix routing, links and the monitor pass.
    Mix,
    /// Channel effects and low cut.
    Effects,
    /// Pair links only.
    Links,
    /// Output fader levels only.
    Levels,
    /// Effects, links, routing, levels and solos.
    All,
}

/// One ordered step of a reset action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetStep {
    /// Write the channel defaults and the per-family extras over a field
    /// range.
    ApplyDefaults { start: u16, end: u16 },
    /// Reset the block-3 settings table.
    ResetSettings,
    /// Apply a pair-link transition.
    SetLinks(LinkMode),
    /// Apply a routing transition.
    Routing(RoutingMode),
    /// Apply the monitor/output-fader transition.
    Monitor(MonitorMode),
    /// Rebuild the derived Main display from the new routing.
    RecomputeMain,
    /// Rebuild the Main display for every source whose pair is split after
    /// a link transition.  A split has no Main pass of its own; a join has
    /// already derived the pre-fold value.
    RecomputeMainSplit,
    /// Clear the solo flag on every matrix cell and its solo scope.
    ClearSolos,
    /// Send the Main display to the Main Out pair.
    ApplyMain,
    /// Reconcile every model-owned field from the device.
    Reconcile,
}

/// One semantic reset action.
#[derive(Clone, Copy, Debug)]
pub struct ResetAction {
    pub code: i64,
    pub scope: ResetScope,
    pub steps: &'static [ResetStep],
    /// The link state the action must reach.
    pub expect_links: Option<LinkMode>,
    /// The routing state the action must reach.
    pub expect_routing: Option<RoutingMode>,
    /// The output-fader state the action must reach.
    pub expect_monitor: Option<MonitorMode>,
    /// The action clears every solo flag.
    pub expect_solos_clear: bool,
}

const fn action(
    code: i64,
    scope: ResetScope,
    steps: &'static [ResetStep],
    expect_links: Option<LinkMode>,
    expect_routing: Option<RoutingMode>,
    expect_monitor: Option<MonitorMode>,
    expect_solos_clear: bool,
) -> ResetAction {
    ResetAction {
        code,
        scope,
        steps,
        expect_links,
        expect_routing,
        expect_monitor,
        expect_solos_clear,
    }
}

/// The complete semantic reset table.
pub static ACTIONS: &[ResetAction] = &[
    // 1000: clear all submixes.
    action(
        1000,
        ResetScope::Mix,
        &[
            ResetStep::Routing(RoutingMode::ClearCells),
            ResetStep::RecomputeMain,
            ResetStep::ClearSolos,
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        None,
        Some(RoutingMode::ClearCells),
        None,
        true,
    ),
    // 2000: straight playback.
    action(
        2000,
        ResetScope::Mix,
        &[
            ResetStep::Routing(RoutingMode::StraightPlayback),
            ResetStep::RecomputeMain,
            ResetStep::ClearSolos,
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        None,
        Some(RoutingMode::StraightPlayback),
        None,
        true,
    ),
    // 3000: straight playback into Main Out.
    action(
        3000,
        ResetScope::Mix,
        &[
            ResetStep::Routing(RoutingMode::StraightPlaybackToMain),
            ResetStep::RecomputeMain,
            ResetStep::ClearSolos,
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        None,
        Some(RoutingMode::StraightPlaybackToMain),
        None,
        true,
    ),
    // 4000: output fader levels.
    action(
        4000,
        ResetScope::Levels,
        &[
            ResetStep::Monitor(MonitorMode::SetOutputVolumes),
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        None,
        None,
        Some(MonitorMode::SetOutputVolumes),
        false,
    ),
    // Family 0 selectors (1, 4, 5, 6, 7) go straight to FINISH in
    // reset_mix: no routing pass and no step-7 Main pass for family 0.  A
    // reset that splits pairs still settles the Main row after the link
    // transition: selector 4 rebuilds every source, selector 6 the sources
    // left split.  Selector 5 uses the join value and adds no pass.  The
    // reset-only pass is open in the decode (O6); the live reference needs
    // it for the deterministic reset-4 campaign.
    // 1: clear channel effects, including the Room EQ class pass.
    action(
        1,
        ResetScope::Effects,
        &[
            ResetStep::ApplyDefaults {
                start: 0x15,
                end: 0x2f,
            },
            ResetStep::Reconcile,
        ],
        None,
        None,
        None,
        false,
    ),
    // 7: clear channel effects without Room EQ.
    action(
        7,
        ResetScope::Effects,
        &[
            ResetStep::ApplyDefaults {
                start: 0x15,
                end: 0x2f,
            },
            ResetStep::Reconcile,
        ],
        None,
        None,
        None,
        false,
    ),
    // 4: every channel split.
    action(
        4,
        ResetScope::Links,
        &[
            ResetStep::SetLinks(LinkMode::Mono),
            ResetStep::RecomputeMain,
            ResetStep::Reconcile,
        ],
        Some(LinkMode::Mono),
        None,
        None,
        false,
    ),
    // 5: every pair joined.
    action(
        5,
        ResetScope::Links,
        &[
            ResetStep::SetLinks(LinkMode::Stereo),
            ResetStep::Reconcile,
        ],
        Some(LinkMode::Stereo),
        None,
        None,
        false,
    ),
    // 6: inputs split, playbacks and outputs joined.
    action(
        6,
        ResetScope::Links,
        &[
            ResetStep::SetLinks(LinkMode::Admon),
            ResetStep::RecomputeMainSplit,
            ResetStep::Reconcile,
        ],
        Some(LinkMode::Admon),
        None,
        None,
        false,
    ),
    // 5002: Total Reset.
    action(
        5002,
        ResetScope::All,
        &[
            ResetStep::ApplyDefaults {
                start: 0x00,
                end: 0x54,
            },
            ResetStep::ResetSettings,
            ResetStep::SetLinks(LinkMode::FromFieldPass),
            ResetStep::Routing(RoutingMode::StraightPlaybackToMain),
            ResetStep::Monitor(MonitorMode::SetOutputVolumes),
            ResetStep::RecomputeMain,
            ResetStep::ClearSolos,
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        Some(LinkMode::FromFieldPass),
        Some(RoutingMode::StraightPlaybackToMain),
        Some(MonitorMode::SetOutputVolumes),
        true,
    ),
    // 5003: Total Reset without Room EQ.
    action(
        5003,
        ResetScope::All,
        &[
            ResetStep::ApplyDefaults {
                start: 0x15,
                end: 0x2f,
            },
            ResetStep::Routing(RoutingMode::StraightPlaybackToMain),
            ResetStep::Monitor(MonitorMode::ClearAndZero),
            ResetStep::RecomputeMain,
            ResetStep::ClearSolos,
            ResetStep::ApplyMain,
            ResetStep::Reconcile,
        ],
        None,
        Some(RoutingMode::StraightPlaybackToMain),
        Some(MonitorMode::ClearAndZero),
        true,
    ),
];

/// Look up one semantic reset action.
pub fn get(code: i64) -> Option<&'static ResetAction> {
    ACTIONS.iter().find(|action| action.code == code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reset_ops::{self, FieldPass};

    #[test]
    fn the_action_table_covers_the_measured_ops() {
        for op in reset_ops::OPS {
            let action = get(op.code).unwrap_or_else(|| panic!("no action for {}", op.code));
            assert_eq!(
                action.expect_links,
                match op.link {
                    LinkMode::Keep => None,
                    mode => Some(mode),
                },
                "links for {}",
                op.code
            );
            assert_eq!(
                action.expect_routing,
                match op.routing {
                    RoutingMode::Keep => None,
                    mode => Some(mode),
                },
                "routing for {}",
                op.code
            );
            assert_eq!(
                action.expect_monitor,
                match op.monitor {
                    MonitorMode::Keep => None,
                    mode => Some(mode),
                },
                "monitor for {}",
                op.code
            );
            assert_eq!(
                action.expect_solos_clear,
                op.solos || !matches!(op.routing, RoutingMode::Keep),
                "solos for {}",
                op.code
            );
            if let FieldPass::Range(start, end) = op.field {
                assert!(
                    action.steps.iter().any(|step| matches!(
                        step,
                        ResetStep::ApplyDefaults {
                            start: s,
                            end: e
                        } if *s == start && *e == end
                    )),
                    "field pass for {}",
                    op.code
                );
            }
            assert_eq!(
                action.steps.iter().any(|step| *step == ResetStep::ResetSettings),
                op.settings_table,
                "settings for {}",
                op.code
            );
        }
    }
}
