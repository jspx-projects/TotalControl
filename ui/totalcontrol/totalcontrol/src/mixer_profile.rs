//! The server semantic profile, derived from the core profile table.
//!
//! The core [`totalcontrol_core::profile::DeviceProfile`] table is the
//! only declaration of device facts. This module derives the mixer
//! model's [`DeviceProfile`] from one core profile row: copied fields
//! come from the row, and the five things the core table does not
//! state are derived by generic laws over core values:
//!
//! - Channel kinds come from the core channel types (inputs) and the
//!   core output pair kinds (outputs). Playback channels are software.
//! - Port and lane identity groups channels by interconnect: analogue
//!   and S/PDIF channels take two lanes per port; a run of ADAT, MADI
//!   or network channels shares one port with continuing lanes. Ports
//!   are numbered in row order starting at 1. Playback pairs take the
//!   port of the output pair with the same name.
//! - Monitor paths are Main, Main B when the profile carries the
//!   `SpeakerB` global, and one Phones path per stated Phones path
//!   count (derived from the Phones output pairs when the profile
//!   states none).
//! - The matrix shape counts the derived channels, with the Main
//!   destination appended; the fader column follows cell routing.
//!
//! Derivation is total: every profile in the core table derives a
//! profile. Serving authority (which writes the device owns) is a
//! separate table in `driver_map` and still covers the UC and UCX
//! classes only, so projection of any other profile fails loudly
//! there instead of silently taking another model's laws.

#![allow(dead_code)]

use std::collections::BTreeMap;

use totalcontrol_core::capabilities::DeviceCapabilities;
use totalcontrol_core::channel::ChannelType;
use totalcontrol_core::presets::Block5Table;
use totalcontrol_core::profile::{
    DeviceProfile as CoreProfile, GlobalControl, HostConnection, LayoutSpec, MeterSpec,
    OperationSet, PreampSpec, ProfileId, Requirements, RoutingMode,
};
use totalcontrol_core::RmeDevice;

use crate::mixer_model::{
    ChannelId, ChannelKind, Destination, DigitalTransport, Family, MatrixTopology, MonitorPath,
    PathId,
};

/// One channel in a device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelSpec {
    pub id: ChannelId,
    pub kind: ChannelKind,
    pub name: &'static str,
    pub present: bool,
}

/// One monitor path in a device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorPathSpec {
    pub id: PathId,
    pub name: &'static str,
}

/// The model-specific data behind the mixer state.
#[derive(Clone, Debug)]
pub struct DeviceProfile {
    /// The core profile this profile was derived from.
    pub core: &'static CoreProfile,
    pub id: ProfileId,
    pub model: &'static str,
    /// Host connection to the computer.
    pub connection: HostConnection,
    pub channels: Vec<ChannelSpec>,
    pub matrix: MatrixTopology,
    pub monitor: Vec<MonitorPathSpec>,
    /// Output channels in TotalMix display-row order.
    pub output_display_order: Vec<ChannelId>,
    pub routing: RoutingMode,
    pub input_ops: OperationSet,
    pub playback_ops: OperationSet,
    pub output_ops: OperationSet,
    pub globals: totalcontrol_core::profile::GlobalSet,
    pub clock_sources: &'static [&'static str],
    pub preamps: &'static [PreampSpec],
    pub meters: MeterSpec,
    pub layout: LayoutSpec,
    pub device_layout: Option<u32>,
    pub main_display_pairs: Option<[usize; 3]>,
    pub requires: Requirements,
    pub block5: &'static [Block5Table],
    pub phase_without_eq: bool,
    pub channel_width: bool,
    pub dsp: bool,
    /// Record-arm writes are accepted (the record-arm feature gate).
    pub record_arm: bool,
    /// Output balance is derived from the two channel volumes instead
    /// of read from a balance register (mirrors the core profile).
    pub balance_derived: bool,
}

/// The output pairs the Main display scans at one sample rate.
///
/// `cell_helper_a` uses the presence row the device layout selects.  The UCX
/// row has one entry per present output pair: nine at 1x, seven at 2x and six
/// at 4x.  The present channel set carries the same rate rule, so the Main
/// display follows it instead of one fixed captured layout.
pub fn main_display_pairs(profile: &DeviceProfile, sample_rate: u32) -> usize {
    if let Some(counts) = profile.main_display_pairs {
        let kind = if sample_rate >= 176_400 {
            2
        } else if sample_rate >= 88_200 {
            1
        } else {
            0
        };
        return counts[kind].max(1);
    }
    let outputs = present_channels(profile, sample_rate)
        .iter()
        .filter(|channel| channel.family == Family::Output)
        .count();
    (outputs / 2).max(1)
}

/// The channels present at one sample rate.
///
/// The optical port carries six ADAT channels named ADAT 3..8.  At 2x the last
/// four are absent; at 4x all six are absent.  The SPDIF pair stays present.
pub fn present_channels(profile: &DeviceProfile, sample_rate: u32) -> Vec<ChannelId> {
    let adat_limit: u32 = if sample_rate >= 176_400 {
        2
    } else if sample_rate >= 88_200 {
        4
    } else {
        8
    };
    let keep_lanes = adat_limit.saturating_sub(2) as u16;
    profile
        .channels
        .iter()
        .filter(|channel| {
            !matches!(
                channel.kind,
                ChannelKind::Digital(DigitalTransport::Adat)
            ) || channel.id.lane < 2 + keep_lanes
        })
        .map(|channel| channel.id)
        .collect()
}

impl DeviceProfile {
    /// Derive the backend-facing capability view from the profile data.
    /// This mirrors the core profile derivation so the two stay comparable.
    pub fn capabilities(&self) -> DeviceCapabilities {
        self.core.capabilities()
    }
}

/// The mixer channel kind of one core channel type.
fn channel_kind(kind: ChannelType) -> ChannelKind {
    match kind {
        ChannelType::Mic => ChannelKind::MicPreamp,
        ChannelType::Instrument => ChannelKind::Instrument,
        ChannelType::Line => ChannelKind::Line,
        ChannelType::SPDIF => ChannelKind::Digital(DigitalTransport::Spdif),
        ChannelType::ADAT => ChannelKind::Digital(DigitalTransport::Adat),
        ChannelType::Madi => ChannelKind::Digital(DigitalTransport::Madi),
        ChannelType::Network => ChannelKind::Digital(DigitalTransport::Network),
        ChannelType::Phones => ChannelKind::Phones,
    }
}

/// Whether channels of this type share one port across a run.
fn run_shared(kind: ChannelType) -> bool {
    matches!(
        kind,
        ChannelType::ADAT | ChannelType::Madi | ChannelType::Network
    )
}

/// Assign `(port, lane)` to each input type in row order.
///
/// Analogue and S/PDIF channels take two lanes per port. A run of
/// ADAT, MADI or network channels shares one port with continuing
/// lanes. Ports are numbered from 1 in row order.
fn input_ports(types: &[ChannelType]) -> Vec<(u16, u16)> {
    let mut assigned = Vec::with_capacity(types.len());
    let mut port: u16 = 0;
    let mut lane: u16 = 0;
    let mut group: Option<ChannelType> = None;
    for &kind in types {
        let new_group = match group {
            None => true,
            Some(previous) => {
                if run_shared(kind) {
                    previous != kind
                } else {
                    lane >= 2
                }
            }
        };
        if new_group {
            port += 1;
            lane = 0;
        }
        assigned.push((port, lane));
        lane += 1;
        group = Some(kind);
    }
    assigned
}

fn phones_name(index: u16) -> &'static str {
    match index {
        0 => "Phones 1",
        1 => "Phones 2",
        2 => "Phones 3",
        3 => "Phones 4",
        4 => "Phones 5",
        5 => "Phones 6",
        6 => "Phones 7",
        _ => "Phones 8",
    }
}

/// Derive the server semantic profile from one core profile row.
pub fn from_core(core: &'static CoreProfile) -> DeviceProfile {
    let table = core.channels;
    let mut channels: Vec<ChannelSpec> = Vec::new();

    let input_types: Vec<ChannelType> = table
        .inputs
        .iter()
        .map(|input| input.channel_type)
        .collect();
    for (input, (port, lane)) in table.inputs.iter().zip(input_ports(&input_types)) {
        channels.push(ChannelSpec {
            id: ChannelId::new(Family::Input, port, lane),
            kind: channel_kind(input.channel_type),
            name: input.name,
            present: true,
        });
    }

    // Hardware outputs in display-row order. Ports follow the same
    // grouping law over the pair kinds: analogue and S/PDIF pairs take
    // one port each; a run of ADAT, MADI or network pairs shares one
    // port with continuing lanes.
    let mut output_display_order: Vec<ChannelId> = Vec::new();
    let mut port_by_output_name: BTreeMap<&'static str, u16> = BTreeMap::new();
    {
        let mut port: u16 = 0;
        let mut lane: u16 = 0;
        let mut previous: Option<ChannelType> = None;
        for &index in table.output_order {
            let pair = &table.outputs[index];
            let new_group = match previous {
                None => true,
                Some(kind) => !(run_shared(pair.kind) && kind == pair.kind),
            };
            if new_group {
                port += 1;
                lane = 0;
            }
            port_by_output_name.insert(pair.left, port);
            for name in [pair.left, pair.right] {
                let id = ChannelId::new(Family::Output, port, lane);
                output_display_order.push(id);
                channels.push(ChannelSpec {
                    id,
                    kind: channel_kind(pair.kind),
                    name,
                    present: true,
                });
                lane += 1;
            }
            previous = Some(pair.kind);
        }
    }

    // Software playback follows the output pair of the same name; a
    // pair with no namesake output takes its position as its port.
    {
        let mut lane_by_port: BTreeMap<u16, u16> = BTreeMap::new();
        for (index, pair) in table.playback_pairs.iter().enumerate() {
            let port = port_by_output_name
                .get(pair.left)
                .copied()
                .unwrap_or(index as u16 + 1);
            for name in [pair.left, pair.right] {
                let lane = lane_by_port.entry(port).or_insert(0);
                channels.push(ChannelSpec {
                    id: ChannelId::new(Family::Playback, port, *lane),
                    kind: ChannelKind::Software,
                    name,
                    present: true,
                });
                *lane += 1;
            }
        }
    }

    let mut monitor: Vec<MonitorPathSpec> = vec![MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Main,
            index: 0,
        },
        name: "Main",
    }];
    if core.globals.contains(GlobalControl::SpeakerB) {
        monitor.push(MonitorPathSpec {
            id: PathId {
                kind: MonitorPath::MainB,
                index: 0,
            },
            name: "Main B",
        });
    }
    let phones_paths = if core.phones_paths > 0 {
        core.phones_paths as usize
    } else {
        table
            .outputs
            .iter()
            .filter(|pair| pair.kind == ChannelType::Phones)
            .count()
    };
    for index in 0..phones_paths {
        monitor.push(MonitorPathSpec {
            id: PathId {
                kind: MonitorPath::Phones,
                index: index as u16,
            },
            name: phones_name(index as u16),
        });
    }

    DeviceProfile {
        core,
        id: core.id,
        model: core.model_name,
        connection: core.connection,
        channels,
        matrix: MatrixTopology {
            sources: table.inputs.len() + table.playback_pairs.len() * 2,
            destinations: table.outputs.len() * 2 + 1,
            main_destination: Destination::Main,
            fader_column: core.routing == RoutingMode::Cell,
        },
        monitor,
        output_display_order,
        routing: core.routing,
        input_ops: core.input_ops,
        playback_ops: core.playback_ops,
        output_ops: core.output_ops,
        globals: core.globals,
        clock_sources: core.clock_sources,
        preamps: core.preamps,
        meters: core.meters,
        layout: core.layout,
        device_layout: core.device_layout,
        main_display_pairs: core.main_display_pairs,
        requires: core.requires,
        block5: core.block5,
        phase_without_eq: core.phase_without_eq,
        channel_width: core.channel_width,
        dsp: core.dsp,
        record_arm: core.record_arm,
        balance_derived: core.balance_derived,
    }
}

/// The semantic profile of the unit behind a device handle.
///
/// Resolves the backend's profile id, falling back to the exact core
/// profile table by canonical model name for a backend that carries no
/// id. The derivation is total over the profile table; a backend with
/// no resolvable profile panics instead of silently receiving another
/// model's writes.
pub fn for_device<D: RmeDevice>(device: &D) -> &'static DeviceProfile {
    let id = device.profile_id().or_else(|| {
        totalcontrol_core::profiles::by_model_name(device.canonical_model())
            .map(|profile| profile.id)
    });
    match id {
        Some(id) => derived(id),
        None => panic!("no device profile for model {:?}", device.canonical_model()),
    }
}

/// The derived profile for one core profile id.
///
/// The derivation is a pure function of the static core row, so each
/// profile is derived once and shared. Callers on per-cell and
/// per-record paths (cell sync, load) consult a profile per cell;
/// re-deriving it there rebuilt every channel row per cell.
fn derived(id: ProfileId) -> &'static DeviceProfile {
    static CACHE: std::sync::OnceLock<Vec<(ProfileId, &'static DeviceProfile)>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        ProfileId::ALL
            .iter()
            .map(|&id| {
                let profile: &'static DeviceProfile =
                    Box::leak(Box::new(from_core(totalcontrol_core::profiles::profile(id))));
                (id, profile)
            })
            .collect()
    });
    cache
        .iter()
        .find(|(candidate, _)| *candidate == id)
        .map(|(_, profile)| *profile)
        .expect("every profile id is in the derivation cache")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn derived(id: ProfileId) -> DeviceProfile {
        from_core(totalcontrol_core::profiles::profile(id))
    }

    fn family_channels<'a>(profile: &'a DeviceProfile, family: Family) -> Vec<&'a ChannelSpec> {
        profile
            .channels
            .iter()
            .filter(|channel| channel.id.family == family)
            .collect()
    }

    #[test]
    fn the_ucx_has_eighteen_channels_per_family() {
        let profile = derived(ProfileId::UcxIf0);
        for family in [Family::Input, Family::Playback, Family::Output] {
            assert_eq!(family_channels(&profile, family).len(), 18, "{family:?}");
        }
    }

    #[test]
    fn the_ucx_main_display_scans_the_present_output_pairs() {
        let profile = derived(ProfileId::UcxIf0);
        assert_eq!(main_display_pairs(&profile, 48_000), 9);
        assert_eq!(main_display_pairs(&profile, 96_000), 7);
        assert_eq!(main_display_pairs(&profile, 192_000), 6);
    }

    #[test]
    fn the_front_inputs_are_instrument_and_the_line_inputs_stay_line() {
        let profile = derived(ProfileId::UcxIf0);
        let inputs = family_channels(&profile, Family::Input);
        assert_eq!(inputs[0].kind, ChannelKind::MicPreamp);
        assert_eq!(inputs[2].kind, ChannelKind::Instrument);
        assert_eq!(inputs[3].kind, ChannelKind::Instrument);
        assert_eq!(inputs[4].kind, ChannelKind::Line);
    }

    #[test]
    fn every_ucx_channel_identity_is_unique() {
        let profile = derived(ProfileId::UcxIf0);
        let ids: BTreeSet<ChannelId> = profile.channels.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), profile.channels.len());
    }

    #[test]
    fn the_optical_port_keeps_its_lanes_across_the_families() {
        let profile = derived(ProfileId::UcxIf0);
        for family in [Family::Input, Family::Playback, Family::Output] {
            let adat: Vec<&ChannelSpec> = family_channels(&profile, family)
                .into_iter()
                .filter(|c| c.name.starts_with("AS ") || c.name.starts_with("ADAT "))
                .collect();
            assert_eq!(adat.len(), 8, "{family:?}");
            let port = adat[0].id.port;
            assert!(adat.iter().all(|c| c.id.port == port), "{family:?}");
            let lanes: Vec<u16> = adat.iter().map(|c| c.id.lane).collect();
            assert_eq!(lanes, vec![0, 1, 2, 3, 4, 5, 6, 7], "{family:?}");
        }
    }

    #[test]
    fn the_ucx_matrix_has_thirty_six_sources_and_nineteen_destinations() {
        let profile = derived(ProfileId::UcxIf0);
        assert_eq!(profile.matrix.sources, 36);
        assert_eq!(profile.matrix.destinations, 19);
        assert!(profile.matrix.fader_column);
    }

    #[test]
    fn the_output_row_covers_every_output_once() {
        let profile = derived(ProfileId::UcxIf0);
        let row: BTreeSet<ChannelId> = profile.output_display_order.iter().copied().collect();
        let outputs: BTreeSet<ChannelId> = family_channels(&profile, Family::Output)
            .iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(row, outputs);
        assert_eq!(profile.output_display_order.len(), 18);
    }

    #[test]
    fn every_profile_channel_is_a_valid_channel_address() {
        let profile = derived(ProfileId::UcxIf0);
        for channel in &profile.channels {
            assert!(channel.id.port.0 >= 1, "{channel:?}");
        }
    }

    #[test]
    fn the_monitor_paths_are_main_main_b_and_four_phones() {
        let profile = derived(ProfileId::UcxIf0);
        let kinds: Vec<(MonitorPath, u16)> =
            profile.monitor.iter().map(|p| (p.id.kind, p.id.index)).collect();
        assert_eq!(
            kinds,
            vec![
                (MonitorPath::Main, 0),
                (MonitorPath::MainB, 0),
                (MonitorPath::Phones, 0),
                (MonitorPath::Phones, 1),
                (MonitorPath::Phones, 2),
                (MonitorPath::Phones, 3),
            ]
        );
    }

    #[test]
    fn the_uc_derives_the_ucx_channel_row_with_its_own_model() {
        let uc = derived(ProfileId::UcPc);
        let ucx = derived(ProfileId::UcxIf0);
        assert_eq!(uc.model, "Fireface UC");
        assert_eq!(uc.channels, ucx.channels);
        assert_eq!(uc.output_display_order, ucx.output_display_order);
        assert_eq!(uc.monitor.len(), ucx.monitor.len());
        assert!(!uc.dsp);
        assert!(ucx.dsp);
    }

    #[test]
    fn the_babyface_classic_derives_its_pair_topology() {
        let profile = derived(ProfileId::BabyfaceClassic);
        assert_eq!(family_channels(&profile, Family::Input).len(), 10);
        assert_eq!(family_channels(&profile, Family::Playback).len(), 12);
        assert_eq!(family_channels(&profile, Family::Output).len(), 12);
        assert_eq!(profile.matrix.sources, 22);
        assert_eq!(profile.matrix.destinations, 13);
        assert!(!profile.matrix.fader_column);
        let names: Vec<(&'static str, MonitorPath)> = profile
            .monitor
            .iter()
            .map(|path| (path.name, path.id.kind))
            .collect();
        assert_eq!(
            names,
            vec![
                ("Main", MonitorPath::Main),
                ("Phones 1", MonitorPath::Phones),
                ("Phones 2", MonitorPath::Phones),
                ("Phones 3", MonitorPath::Phones),
                ("Phones 4", MonitorPath::Phones),
            ]
        );
        let phones = family_channels(&profile, Family::Output)
            .iter()
            .filter(|c| c.kind == ChannelKind::Phones)
            .count();
        assert_eq!(phones, 2);
    }

    #[test]
    fn every_profile_derives_with_unique_identities_and_core_capabilities() {
        for id in ProfileId::ALL {
            let core = totalcontrol_core::profiles::profile(id);
            let profile = from_core(core);
            assert_eq!(profile.id, id, "{id:?}");
            assert_eq!(profile.model, core.model_name, "{id:?}");
            let counts = |family: Family| {
                profile
                    .channels
                    .iter()
                    .filter(|c| c.id.family == family)
                    .count()
            };
            assert_eq!(counts(Family::Input), core.channels.inputs.len(), "{id:?}");
            assert_eq!(
                counts(Family::Playback),
                core.channels.playback_pairs.len() * 2,
                "{id:?}"
            );
            assert_eq!(
                counts(Family::Output),
                core.channels.outputs.len() * 2,
                "{id:?}"
            );
            let ids: BTreeSet<ChannelId> = profile.channels.iter().map(|c| c.id).collect();
            assert_eq!(ids.len(), profile.channels.len(), "{id:?}");
            assert_eq!(
                profile.output_display_order.len(),
                core.channels.outputs.len() * 2,
                "{id:?}"
            );
            let row: BTreeSet<ChannelId> =
                profile.output_display_order.iter().copied().collect();
            assert_eq!(row.len(), profile.output_display_order.len(), "{id:?}");
            assert_eq!(profile.capabilities(), core.capabilities(), "{id:?}");
        }
    }
}
