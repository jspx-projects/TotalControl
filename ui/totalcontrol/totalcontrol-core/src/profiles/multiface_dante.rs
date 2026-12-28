//! Multiface Dante device profile (TotalMix FX product 0x23).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (40 inputs / 40 playback / 42 outputs at 1x; the two extra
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
//! The preamp rows carry no phantom.
//! The input mask has no phantom bit and the resolver has no slot for this product.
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
        Operation::Phantom,
        Operation::Pad,
        Operation::Instrument,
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
        ("Dante 1", Network), ("Dante 2", Network), ("Dante 3", Network), ("Dante 4", Network),
        ("Dante 5", Network), ("Dante 6", Network), ("Dante 7", Network), ("Dante 8", Network),
        ("Dante 9", Network), ("Dante 10", Network), ("Dante 11", Network), ("Dante 12", Network),
        ("Dante 13", Network), ("Dante 14", Network), ("Dante 15", Network), ("Dante 16", Network),
        ("Dante 17", Network), ("Dante 18", Network), ("Dante 19", Network), ("Dante 20", Network),
        ("Dante 21", Network), ("Dante 22", Network), ("Dante 23", Network), ("Dante 24", Network),
        ("Dante 25", Network), ("Dante 26", Network), ("Dante 27", Network), ("Dante 28", Network),
        ("Dante 29", Network), ("Dante 30", Network), ("Dante 31", Network), ("Dante 32", Network),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("Dante 1", "Dante 2"), ("Dante 3", "Dante 4"), ("Dante 5", "Dante 6"), ("Dante 7", "Dante 8"),
        ("Dante 9", "Dante 10"), ("Dante 11", "Dante 12"), ("Dante 13", "Dante 14"), ("Dante 15", "Dante 16"),
        ("Dante 17", "Dante 18"), ("Dante 19", "Dante 20"), ("Dante 21", "Dante 22"), ("Dante 23", "Dante 24"),
        ("Dante 25", "Dante 26"), ("Dante 27", "Dante 28"), ("Dante 29", "Dante 30"), ("Dante 31", "Dante 32"),
        ("PH L", "PH R"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("Dante 1", "Dante 2"), ("Dante 3", "Dante 4"), ("Dante 5", "Dante 6"), ("Dante 7", "Dante 8"),
        ("Dante 9", "Dante 10"), ("Dante 11", "Dante 12"), ("Dante 13", "Dante 14"), ("Dante 15", "Dante 16"),
        ("Dante 17", "Dante 18"), ("Dante 19", "Dante 20"), ("Dante 21", "Dante 22"), ("Dante 23", "Dante 24"),
        ("Dante 25", "Dante 26"), ("Dante 27", "Dante 28"), ("Dante 29", "Dante 30"), ("Dante 31", "Dante 32"),
       
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20],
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
    min_inputs: 40,
    min_outputs: 42,
    min_playback: 40,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::MultifaceDante,
    model_name: "Multiface Dante",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([21, 13, 9]),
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
        assert_eq!(CHANNELS.input_count(), 40);
        assert_eq!(CHANNELS.output_pair_count(), 21);
        assert_eq!(CHANNELS.playback_pairs.len(), 20);
    }
}
