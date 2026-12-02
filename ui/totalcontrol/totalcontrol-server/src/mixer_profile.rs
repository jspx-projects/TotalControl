//! Device profiles for the mixer-state model.
//!
//! The profile supplies the stable channel identities, channel kinds, matrix
//! shape and monitor paths. It does not serve state and does not open a
//! device. The UCX profile is the first concrete instance.

#![allow(dead_code)]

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceProfile {
    pub model: &'static str,
    pub channels: &'static [ChannelSpec],
    pub matrix: MatrixTopology,
    pub monitor: &'static [MonitorPathSpec],
    /// Output channels in TotalMix display-row order.
    pub output_display_order: &'static [ChannelId],
}

const ANALOG_1_2: u16 = 1;
const ANALOG_3_4: u16 = 2;
const ANALOG_5_6: u16 = 3;
const ANALOG_7_8: u16 = 4;
const COAXIAL: u16 = 5;
const OPTICAL: u16 = 6;

const fn input(port: u16, lane: u16, kind: ChannelKind, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Input, port, lane),
        kind,
        name,
        present: true,
    }
}

const fn playback(port: u16, lane: u16, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Playback, port, lane),
        kind: ChannelKind::Software,
        name,
        present: true,
    }
}

const fn output(port: u16, lane: u16, kind: ChannelKind, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Output, port, lane),
        kind,
        name,
        present: true,
    }
}

/// The UCX channels in TotalMix row order. The output row is AN, PH, SPDIF,
/// AS, ADAT; the internal device model is separate.
pub static UCX_CHANNELS: &[ChannelSpec] = &[
    // Inputs.
    input(ANALOG_1_2, 0, ChannelKind::MicPreamp, "Mic 1"),
    input(ANALOG_1_2, 1, ChannelKind::MicPreamp, "Mic 2"),
    input(ANALOG_3_4, 0, ChannelKind::Line, "AN 3"),
    input(ANALOG_3_4, 1, ChannelKind::Line, "AN 4"),
    input(ANALOG_5_6, 0, ChannelKind::Line, "AN 5"),
    input(ANALOG_5_6, 1, ChannelKind::Line, "AN 6"),
    input(ANALOG_7_8, 0, ChannelKind::Line, "AN 7"),
    input(ANALOG_7_8, 1, ChannelKind::Line, "AN 8"),
    input(COAXIAL, 0, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF L"),
    input(COAXIAL, 1, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF R"),
    input(OPTICAL, 0, ChannelKind::Digital(DigitalTransport::Adat), "AS 1"),
    input(OPTICAL, 1, ChannelKind::Digital(DigitalTransport::Adat), "AS 2"),
    input(OPTICAL, 2, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 3"),
    input(OPTICAL, 3, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 4"),
    input(OPTICAL, 4, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 5"),
    input(OPTICAL, 5, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 6"),
    input(OPTICAL, 6, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 7"),
    input(OPTICAL, 7, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 8"),
    // Software playback.
    playback(ANALOG_1_2, 0, "AN 1"),
    playback(ANALOG_1_2, 1, "AN 2"),
    playback(ANALOG_3_4, 0, "AN 3"),
    playback(ANALOG_3_4, 1, "AN 4"),
    playback(ANALOG_5_6, 0, "AN 5"),
    playback(ANALOG_5_6, 1, "AN 6"),
    playback(ANALOG_7_8, 0, "PH 7"),
    playback(ANALOG_7_8, 1, "PH 8"),
    playback(COAXIAL, 0, "SPDIF L"),
    playback(COAXIAL, 1, "SPDIF R"),
    playback(OPTICAL, 0, "AS 1"),
    playback(OPTICAL, 1, "AS 2"),
    playback(OPTICAL, 2, "ADAT 3"),
    playback(OPTICAL, 3, "ADAT 4"),
    playback(OPTICAL, 4, "ADAT 5"),
    playback(OPTICAL, 5, "ADAT 6"),
    playback(OPTICAL, 6, "ADAT 7"),
    playback(OPTICAL, 7, "ADAT 8"),
    // Hardware outputs in TotalMix row order.
    output(ANALOG_1_2, 0, ChannelKind::Line, "AN 1"),
    output(ANALOG_1_2, 1, ChannelKind::Line, "AN 2"),
    output(ANALOG_3_4, 0, ChannelKind::Line, "AN 3"),
    output(ANALOG_3_4, 1, ChannelKind::Line, "AN 4"),
    output(ANALOG_5_6, 0, ChannelKind::Line, "AN 5"),
    output(ANALOG_5_6, 1, ChannelKind::Line, "AN 6"),
    output(ANALOG_7_8, 0, ChannelKind::Phones, "PH 7"),
    output(ANALOG_7_8, 1, ChannelKind::Phones, "PH 8"),
    output(COAXIAL, 0, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF L"),
    output(COAXIAL, 1, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF R"),
    output(OPTICAL, 0, ChannelKind::Digital(DigitalTransport::Adat), "AS 1"),
    output(OPTICAL, 1, ChannelKind::Digital(DigitalTransport::Adat), "AS 2"),
    output(OPTICAL, 2, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 3"),
    output(OPTICAL, 3, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 4"),
    output(OPTICAL, 4, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 5"),
    output(OPTICAL, 5, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 6"),
    output(OPTICAL, 6, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 7"),
    output(OPTICAL, 7, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 8"),
];

static UCX_MONITOR: &[MonitorPathSpec] = &[
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Main,
            index: 0,
        },
        name: "Main",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::MainB,
            index: 0,
        },
        name: "Main B",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Phones,
            index: 0,
        },
        name: "Phones",
    },
];

static UCX_OUTPUT_ROW: &[ChannelId] = &[
    ChannelId::new(Family::Output, ANALOG_1_2, 0),
    ChannelId::new(Family::Output, ANALOG_1_2, 1),
    ChannelId::new(Family::Output, ANALOG_3_4, 0),
    ChannelId::new(Family::Output, ANALOG_3_4, 1),
    ChannelId::new(Family::Output, ANALOG_5_6, 0),
    ChannelId::new(Family::Output, ANALOG_5_6, 1),
    ChannelId::new(Family::Output, ANALOG_7_8, 0),
    ChannelId::new(Family::Output, ANALOG_7_8, 1),
    ChannelId::new(Family::Output, COAXIAL, 0),
    ChannelId::new(Family::Output, COAXIAL, 1),
    ChannelId::new(Family::Output, OPTICAL, 0),
    ChannelId::new(Family::Output, OPTICAL, 1),
    ChannelId::new(Family::Output, OPTICAL, 2),
    ChannelId::new(Family::Output, OPTICAL, 3),
    ChannelId::new(Family::Output, OPTICAL, 4),
    ChannelId::new(Family::Output, OPTICAL, 5),
    ChannelId::new(Family::Output, OPTICAL, 6),
    ChannelId::new(Family::Output, OPTICAL, 7),
];

/// The Fireface UCX as a device profile.
pub static UCX: DeviceProfile = DeviceProfile {
    model: "Fireface UCX",
    channels: UCX_CHANNELS,
    matrix: MatrixTopology {
        sources: 36,
        destinations: 19,
        main_destination: Destination::Main,
        fader_column: true,
    },
    monitor: UCX_MONITOR,
    output_display_order: UCX_OUTPUT_ROW,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_ucx_has_eighteen_channels_per_family() {
        for family in [Family::Input, Family::Playback, Family::Output] {
            assert_eq!(
                UCX.channels.iter().filter(|c| c.id.family == family).count(),
                18,
                "{family:?}"
            );
        }
    }

    #[test]
    fn every_ucx_channel_identity_is_unique() {
        let ids: BTreeSet<_> = UCX.channels.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), UCX.channels.len());
    }

    #[test]
    fn the_optical_port_keeps_its_lanes_across_the_families() {
        let adat8: Vec<_> = UCX
            .channels
            .iter()
            .filter(|c| c.id.port == crate::mixer_model::PortId(OPTICAL) && c.id.lane == 7)
            .map(|c| c.id.family)
            .collect();
        assert!(adat8.contains(&Family::Input));
        assert!(adat8.contains(&Family::Playback));
        assert!(adat8.contains(&Family::Output));
        assert!(UCX.channels.iter().any(|c| c.name == "ADAT 8"));
    }

    #[test]
    fn the_ucx_matrix_has_thirty_six_sources_and_nineteen_destinations() {
        assert_eq!(UCX.matrix.sources, 36);
        assert_eq!(UCX.matrix.destinations, 19);
        assert_eq!(UCX.matrix.main_destination, Destination::Main);
        assert!(UCX.matrix.fader_column);
    }

    #[test]
    fn the_output_row_covers_every_output_once() {
        let row: BTreeSet<_> = UCX.output_display_order.iter().copied().collect();
        let outputs: BTreeSet<_> = UCX
            .channels
            .iter()
            .filter(|c| c.id.family == Family::Output)
            .map(|c| c.id)
            .collect();
        assert_eq!(row, outputs);
        assert_eq!(UCX.output_display_order.len(), 18);
        assert_eq!(
            UCX.output_display_order.first(),
            Some(&ChannelId::new(Family::Output, ANALOG_1_2, 0))
        );
    }

    #[test]
    fn every_profile_channel_is_a_valid_channel_address() {
        use crate::mixer_model::{Address, FieldId};
        for channel in UCX.channels {
            let address = Address::Channel {
                channel: channel.id,
                field: FieldId::Mute,
            };
            assert!(address.is_valid(), "{}", channel.name);
        }
    }

    #[test]
    fn the_monitor_paths_are_main_main_b_and_phones() {
        assert_eq!(UCX.monitor.len(), 3);
        assert!(UCX
            .monitor
            .iter()
            .any(|path| path.id.kind == MonitorPath::Main));
        assert!(UCX
            .monitor
            .iter()
            .any(|path| path.id.kind == MonitorPath::MainB));
        assert!(UCX
            .monitor
            .iter()
            .any(|path| path.id.kind == MonitorPath::Phones));
    }
}
