//! Digiface AES device profile (TotalMix FX product 0x26).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (14 inputs / 16 playback / 16 outputs at 1x). The settings class
//! is USBH19 with a dedicated input head of 9 (including field
//! 0x14) and the shared output head, DSP loop and settings tail;
//! no output-DSP block and no field-15 entry. Channel names are
//! the TotalMix FX factory display names. The two Mic inputs carry
//! preamp rows (max 75, step 1). Operations are the UCX sibling set
//! minus the fields the product masks exclude.
//! Input masks carry no EQ or dynamics bit.
//! Output masks carry no dynamics or FX-return bit.
//! Playback mask is zero, so playback carries no FX send.
//! The remaining operations are provisional. Record arm is false.
//! The kernel driver binds this product on the MADI pitch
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
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Pad,
        Operation::Autoset,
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
        ("AES L", SPDIF), ("AES R", SPDIF), ("SPDIF L", SPDIF), ("SPDIF R", SPDIF),
        ("Mic 1", Mic), ("Mic 2", Mic), ("ADAT 1", ADAT), ("ADAT 2", ADAT),
        ("ADAT 3", ADAT), ("ADAT 4", ADAT), ("ADAT 5", ADAT), ("ADAT 6", ADAT),
        ("ADAT 7", ADAT), ("ADAT 8", ADAT),
    ],
    outputs: [
        ("AES L", "AES R"), ("SPDIF L", "SPDIF R"), ("AN 1", "AN 2"), ("Phones L", "Phones R"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
    ],
    playback: [
        ("AES L", "AES R"), ("SPDIF L", "SPDIF R"), ("AN 1", "AN 2"), ("Phones L", "Phones R"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7],
};
const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 4,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: true,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 5,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: true,
        instrument: false,
        level: false,
        autoset: true,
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
    min_inputs: 14,
    min_outputs: 16,
    min_playback: 16,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::DigifaceAes,
    model_name: "Digiface AES",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "AES In", "SPDIF In", "Optical In"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([8, 6, 5]),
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
        assert_eq!(CHANNELS.input_count(), 14);
        assert_eq!(CHANNELS.output_pair_count(), 8);
        assert_eq!(CHANNELS.playback_pairs.len(), 8);
    }
}
