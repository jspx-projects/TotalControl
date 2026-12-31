//! Fireface UC profile.
//!
//! The UC has the same 18-in / 18-out TotalMix **topology** as the UCX, with
//! no EQ/dynamics/FX section. The topology data is shared below, but protocol,
//! register, meter and feature rules are not: see `docs/DEVICE-PROFILES.md`.
//! The active UC path is interrupt IF5; the ISO IF0 description in
//! `docs/DRIVER-SPEC.md` is the parked UCX path.

use crate::channel::ChannelType;
use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, OutputPairSpec, PreampSpec, ProfileId, ReadPolicy, Requirements,
    RoutingMode,
};

use super::ucx;

const fn pair(left: &'static str, right: &'static str, kind: ChannelType) -> OutputPairSpec {
    OutputPairSpec { left, right, kind }
}

/// Hardware output pairs in device order, each with the
/// interconnect it carries.
const PAIRS: &[OutputPairSpec] = &[
    pair("AN 1", "AN 2", ChannelType::Line),
    pair("AN 3", "AN 4", ChannelType::Line),
    pair("AN 5", "AN 6", ChannelType::Line),
    pair("PH 7", "PH 8", ChannelType::Phones),
    pair("SPDIF L", "SPDIF R", ChannelType::SPDIF),
    pair("AS 1", "AS 2", ChannelType::ADAT),
    pair("ADAT 3", "ADAT 4", ChannelType::ADAT),
    pair("ADAT 5", "ADAT 6", ChannelType::ADAT),
    pair("ADAT 7", "ADAT 8", ChannelType::ADAT),
];

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: (ucx::CHANNELS.inputs),
    outputs: (PAIRS),
    playback: (ucx::CHANNELS.playback_pairs),
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8],
};

const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Phase,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Pad,
        Operation::Instrument,
    ],
    &[Operation::Gain],
);

const PLAYBACK_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Width,
        Operation::Ms,
    ],
    &[],
);

const OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Mute,
        Operation::Balance,
        Operation::Phase,
        Operation::Link,
        Operation::NoTrim,
        Operation::Loopback,
        Operation::TalkbackReceive,
        Operation::Cue,
    ],
    &[Operation::Volume, Operation::Balance],
);

// User-operable device settings. The options-word transport bits (MIDI,
// stream/interface mode, large buffer) are not controls.
const GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::WordClockTermination,
        GlobalControl::Talkback,
        GlobalControl::Dim,
        GlobalControl::SpeakerB,
        GlobalControl::Mono,
        GlobalControl::Pitch,
    ],
    &[],
);

const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(18.0),
        gain_step: 0.5,
        phantom: false,
        pad: true,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(18.0),
        gain_step: 0.5,
        phantom: false,
        pad: true,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UcClass1,
    hardware: true,
    playback: false,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 18,
    min_outputs: 18,
    min_playback: 18,
    meter_len: Some(324),
};

pub const PC: DeviceProfile = DeviceProfile {
    id: ProfileId::UcPc,
    model_name: "Fireface UC",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "SPDIF Coaxial", "Optical", "Word Clock", "LTC"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([9, 7, 6]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: true,
    channel_width: true,
    dsp: false,
    record_arm: false,
    balance_derived: true,
    line_in_ref_split: false,
    ref_level_without_input_level: true,
    equal_power_pan_only: true,
    output_strip_level_is_ref_code: false,
    // Two logical MIDI ports (FIREFFACE-UC-PROTOCOL-SPEC §11.3).
    midi_ports: 2,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

pub const AP: DeviceProfile = DeviceProfile {
    id: ProfileId::UcAp,
    ..PC
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;
    use crate::channel::ChannelType;

    #[test]
    fn inputs_3_and_4_are_instrument_inputs_not_line_inputs() {
        assert_eq!(CHANNELS.inputs[2].channel_type, ChannelType::Instrument);
        assert_eq!(CHANNELS.inputs[3].channel_type, ChannelType::Instrument);
        for input in &CHANNELS.inputs[4..8] {
            assert_eq!(input.channel_type, ChannelType::Line);
        }
    }

    #[test]
    fn uc_capabilities_match_the_implemented_channel_controls() {
        let caps = super::PC.capabilities();
        assert!(caps.channel_width);
        assert!(caps.ms_proc);
        assert!(caps.pitch);
        assert!(caps.talkback);
        assert!(caps.loopback);
        assert!(!caps.an12);
        assert!(!caps.input_link);
    }

    #[test]
    fn hardware_output_row_is_numeric_ascending_with_phones_at_out_7_8() {
        // Out 1/2 AN1/2, 3/4 AN3/4, 5/6 AN5/6, 7/8 the phones (TotalMix
        // default name "PH 7/8", the unbalanced front-panel jack pair), then
        // SPDIF and ADAT.  The display order is the block order.
        assert_eq!(CHANNELS.output_order, &[0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(CHANNELS.outputs[3].left, "PH 7");
        assert_eq!(CHANNELS.outputs[3].right, "PH 8");
        assert_eq!(CHANNELS.outputs[4].left, "SPDIF L");
    }
}
