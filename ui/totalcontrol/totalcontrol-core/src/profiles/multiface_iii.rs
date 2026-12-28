//! Multiface III device profile (TotalMix FX product 0x22).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (24 inputs / 24 playback / 26 outputs at 1x; the two extra
//! outputs are the phones pair). The settings class is USBH19 with
//! the shared-tail descriptor set (input head of 6, output head of
//! 4, DSP loop of 15, settings tail of 5; no output-DSP block and
//! no field-15 entry). Channel names are the TotalMix FX factory
//! display names. Inputs 0..7 carry preamp rows (max 12, step 0.5).
//! Operations are the UCX sibling set
//! minus the fields the product masks exclude.
//! Input masks carry no dynamics or FX-send bit.
//! Output masks carry no dynamics or FX-return bit.
//! Playback mask is zero, so playback carries no FX send.
//! The remaining operations are provisional. Record arm is
//! false. The kernel driver binds this product on the MADI pitch
//! transport (audio, meters and the EP `0x0b`/`0x8a` word pair);
//! hardware stream-open confirmation is pending.

use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout,
    MeterSpec, Operation,
    OperationSet,
    PreampSpec, ProfileId,
    ReadPolicy, Requirements, RoutingMode,
};
const GLOBALS: GlobalSet = GlobalSet::new(
    &[GlobalControl::ClockSource, GlobalControl::SampleRate],
    &[],
);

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
        Operation::Eq,
        Operation::LowCut,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Level,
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
        Operation::Eq,
        Operation::LowCut,
        Operation::NoTrim,
        Operation::Loopback,
        Operation::TalkbackReceive,
        Operation::Cue,
        Operation::RefLevel,
    ],
    &[Operation::Volume, Operation::Balance],
);

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic), ("AN 2", Mic), ("AN 3", Mic), ("AN 4", Mic),
        ("AN 5", Mic), ("AN 6", Mic), ("AN 7", Mic), ("AN 8", Mic),
        ("ADAT 1", ADAT), ("ADAT 2", ADAT), ("ADAT 3", ADAT), ("ADAT 4", ADAT),
        ("ADAT 5", ADAT), ("ADAT 6", ADAT), ("ADAT 7", ADAT), ("ADAT 8", ADAT),
        ("ADAT 9", ADAT), ("ADAT 10", ADAT), ("ADAT 11", ADAT), ("ADAT 12", ADAT),
        ("ADAT 13", ADAT), ("ADAT 14", ADAT), ("ADAT 15", ADAT), ("ADAT 16", ADAT),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
        ("ADAT 9", "ADAT 10"), ("ADAT 11", "ADAT 12"), ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"),
        ("PH L", "PH R"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
        ("ADAT 9", "ADAT 10"), ("ADAT 11", "ADAT 12"), ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"),
       
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
};
const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 4,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 5,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 6,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 7,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];
const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 24,
    min_outputs: 26,
    min_playback: 24,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::MultifaceIii,
    model_name: "Multiface III",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Word", "Optical 1", "Optical 2"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([13, 9, 7]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: true,
    dsp: true,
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
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 24);
        assert_eq!(CHANNELS.output_pair_count(), 13);
        assert_eq!(CHANNELS.playback_pairs.len(), 12);
    }
}
