//! Digiface USB device profile (TotalMix FX product 0x20).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (32 inputs / 34 playback / 34 outputs at 1x). The settings class is
//! the MADIface class. Channel structure by port: four optical ports
//! of 8 ADAT channels each, plus one analog phones pair as the last
//! output pair. Channel names are the TotalMix FX factory display
//! names (branch B of `FUN_14005e140`, generated ADAT 1..32 array at
//! `0x1401b2870` plus PH L/R). Operations are a minimal provisional
//! set (no preamps,
//! no DSP section); the per-product capability-mask bits are not yet
//! differential-decoded. Audio streams through the mainline USB audio
//! driver; the control interface is a separate future driver. No
//! kernel or backend exists yet; this profile is reachable through
//! the mock simulation only.

use crate::channel::ChannelType;
use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, OutputPairSpec, ProfileId, Requirements, RoutingMode,
};

macro_rules! adat_pairs {
    ($(($l:literal, $r:literal)),+ $(,)?) => {
        &[ $( OutputPairSpec { left: $l, right: $r, kind: ChannelType::ADAT } ),+ ]
    };
}

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("ADAT 1", ADAT), ("ADAT 2", ADAT), ("ADAT 3", ADAT), ("ADAT 4", ADAT),
        ("ADAT 5", ADAT), ("ADAT 6", ADAT), ("ADAT 7", ADAT), ("ADAT 8", ADAT),
        ("ADAT 9", ADAT), ("ADAT 10", ADAT), ("ADAT 11", ADAT), ("ADAT 12", ADAT),
        ("ADAT 13", ADAT), ("ADAT 14", ADAT), ("ADAT 15", ADAT), ("ADAT 16", ADAT),
        ("ADAT 17", ADAT), ("ADAT 18", ADAT), ("ADAT 19", ADAT), ("ADAT 20", ADAT),
        ("ADAT 21", ADAT), ("ADAT 22", ADAT), ("ADAT 23", ADAT), ("ADAT 24", ADAT),
        ("ADAT 25", ADAT), ("ADAT 26", ADAT), ("ADAT 27", ADAT), ("ADAT 28", ADAT),
        ("ADAT 29", ADAT), ("ADAT 30", ADAT), ("ADAT 31", ADAT), ("ADAT 32", ADAT),
    ],
    outputs: (
        adat_pairs![
            ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"),
            ("ADAT 7", "ADAT 8"), ("ADAT 9", "ADAT 10"), ("ADAT 11", "ADAT 12"),
            ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"), ("ADAT 17", "ADAT 18"),
            ("ADAT 19", "ADAT 20"), ("ADAT 21", "ADAT 22"), ("ADAT 23", "ADAT 24"),
            ("ADAT 25", "ADAT 26"), ("ADAT 27", "ADAT 28"), ("ADAT 29", "ADAT 30"),
            ("ADAT 31", "ADAT 32"), ("PH L", "PH R"),
        ]
    ),
    playback: (
        adat_pairs![
            ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"),
            ("ADAT 7", "ADAT 8"), ("ADAT 9", "ADAT 10"), ("ADAT 11", "ADAT 12"),
            ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"), ("ADAT 17", "ADAT 18"),
            ("ADAT 19", "ADAT 20"), ("ADAT 21", "ADAT 22"), ("ADAT 23", "ADAT 24"),
            ("ADAT 25", "ADAT 26"), ("ADAT 27", "ADAT 28"), ("ADAT 29", "ADAT 30"),
            ("ADAT 31", "ADAT 32"), ("PH L", "PH R"),
        ]
    ),
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
};

pub(crate) const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
    ],
    &[],
);

pub(crate) const PLAYBACK_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
    ],
    &[],
);

/// The output mask is bit 19 only (`0x80000`, field 12), the Loopback
/// field bit of the UC/UCX outputs.
pub(crate) const OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Mute,
        Operation::Name,
        Operation::Loopback,
    ],
    &[Operation::Volume],
);

pub(crate) const GLOBALS: GlobalSet = GlobalSet::new(
    &[GlobalControl::ClockSource, GlobalControl::SampleRate],
    &[],
);

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 32,
    min_outputs: 34,
    min_playback: 34,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::DigifaceUsb,
    model_name: "Digiface USB",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    // Own table in the USB Settings app (timerAction: 0x100010ad0).
    clock_sources: &[
        "Internal",
        "ADAT 1 In",
        "ADAT 2 In",
        "ADAT 3 In",
        "ADAT 4 In",
    ],
    preamps: &[],
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([17, 9, 5]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: false,
    dsp: false,
    record_arm: false,
    balance_derived: false,
    line_in_ref_split: true,
    ref_level_without_input_level: false,
    equal_power_pan_only: false,
    output_strip_level_is_ref_code: false,
    midi_ports: 0,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_is_32_in_34_out() {
        assert_eq!(CHANNELS.input_count(), 32);
        assert_eq!(CHANNELS.output_pair_count(), 17);
        assert_eq!(CHANNELS.playback_pairs.len(), 17);
    }
}
