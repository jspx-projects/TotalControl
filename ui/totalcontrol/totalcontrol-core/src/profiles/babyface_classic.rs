//! Babyface-classic device profile.
//!
//! Ten hardware inputs (two analog, eight optical), six output pairs and
//! twelve software playback channels.  The optical port carries ADAT or
//! S/PDIF; in S/PDIF mode the first optical pair is S/PDIF L/R.  The
//! output blocks are in device order, so the display order is the
//! identity.

use crate::channel::ChannelType;
use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, InputSpec, LayoutSpec, MeterLayout,
    MeterSpec, Operation, OperationSet, OutputPairSpec, PreampSpec, ProfileId, ReadPolicy,
    Requirements, RoutingMode,
};

const fn input(name: &'static str, channel_type: ChannelType) -> InputSpec {
    InputSpec { name, channel_type }
}

const fn pair(left: &'static str, right: &'static str, kind: ChannelType) -> OutputPairSpec {
    OutputPairSpec { left, right, kind }
}

const PAIRS: &[OutputPairSpec] = &[
    pair("AN 1", "AN 2", ChannelType::Line),
    pair("PH 3", "PH 4", ChannelType::Phones),
    pair("AS 1", "AS 2", ChannelType::ADAT),
    pair("ADAT 3", "ADAT 4", ChannelType::ADAT),
    pair("ADAT 5", "ADAT 6", ChannelType::ADAT),
    pair("ADAT 7", "ADAT 8", ChannelType::ADAT),
];

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic),
        ("AN 2", Mic),
        ("AS 1", ADAT),
        ("AS 2", ADAT),
        ("ADAT 3", ADAT),
        ("ADAT 4", ADAT),
        ("ADAT 5", ADAT),
        ("ADAT 6", ADAT),
        ("ADAT 7", ADAT),
        ("ADAT 8", ADAT),
    ],
    outputs: (PAIRS),
    playback: (PAIRS),
    order: &[0, 1, 2, 3, 4, 5],
};

const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Gain,
        Operation::Phantom,
        Operation::Instrument,
    ],
    &[],
);

const PLAYBACK_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
    ],
    &[],
);

const OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Balance,
        Operation::Mute,
        Operation::Name,
    ],
    &[],
);

const GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        // The settings law for internal types 1 and 13 carries the
        // optical-out, SPDIF-format and word-clock fields beside
        // clock and sample rate
        // (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 5).
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        // The settings page carries the pitch rate-variation
        // combo and fine slider for this internal type; the DDS
        // send law is type-generic
        // (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 4).
        GlobalControl::Pitch,
    ],
    &[],
);

const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(60.0),
        gain_step: 3.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Host,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(60.0),
        gain_step: 3.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Host,
    },
];

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::BabyfaceClassic,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 10,
    min_outputs: 12,
    min_playback: 12,
    meter_len: Some(512),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::BabyfaceClassic,
    model_name: "Babyface-classic",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Pair,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Optical In"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([6, 4, 3]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: false,
    dsp: false,
    record_arm: false,
    balance_derived: true,
    line_in_ref_split: true,
    ref_level_without_input_level: false,
    equal_power_pan_only: false,
    output_strip_level_is_ref_code: false,
    // One logical MIDI port (BABYFACE-CLASSIC-PROTOCOL-SPEC §2.1).
    midi_ports: 1,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_is_ten_in_twelve_out() {
        assert_eq!(CHANNELS.input_count(), 10);
        assert_eq!(CHANNELS.output_pair_count(), 6);
        assert_eq!(CHANNELS.playback_pairs.len(), 6);
    }
}
