//! Fireface UC II device profile (TotalMix FX product 0x24).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (18/18/18 at 1x). The settings class is USBH19 but this product
//! takes the shared-tail descriptor set (input head of 9, output
//! head of 4, DSP loop of 15, settings tail of 5; no output-DSP
//! block and no field-15 entry), not the UCX II set. Channel names
//! are the TotalMix FX factory display names. Preamp rows are the
//! UCX II rows (inputs 0..1 max 75 fixed; inputs 2..7 version-gated
//! 12/24). Operations are the UCX sibling set
//! minus the fields the product masks exclude.
//! Output masks carry no dynamics or FX-return bit.
//! Playback mask is zero, so playback carries no FX send.
//! The remaining operations are provisional. Record arm is false. Not
//! implemented: no retail product carries this identity, and USB product
//! ID `0x3f81` must not be bound. This profile is reachable through the
//! mock simulation only.

use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout,
    MeterSpec, Operation, OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements,
    RoutingMode,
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
        Operation::Eq,
        Operation::LowCut,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Instrument,
        Operation::Level,
        Operation::Autoset,
    ],
    &[Operation::Gain],
);

const GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        // The Windows settings law for this product (internal type
        // 33) carries the optical-out, SPDIF-format, word-clock and
        // termination controls beside clock and sample rate
        // (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3, 5 and 6).
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::WordClockTermination,
        // Template `0x36` for this internal type (33) carries the
        // pitch rate-variation combo and fine slider; the DDS
        // send law is type-generic
        // (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 4).
        GlobalControl::Pitch,
    ],
    &[],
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
        ("Mic 1", Mic), ("Mic 2", Mic), ("AN 3", Instrument), ("AN 4", Instrument),
        ("AN 5", Line), ("AN 6", Line), ("AN 7", Line), ("AN 8", Line),
        ("SPDIF L", SPDIF), ("SPDIF R", SPDIF), ("AS 1", ADAT), ("AS 2", ADAT),
        ("ADAT 3", ADAT), ("ADAT 4", ADAT), ("ADAT 5", ADAT), ("ADAT 6", ADAT),
        ("ADAT 7", ADAT), ("ADAT 8", ADAT),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("PH 7", "PH 8"),
        ("SPDIF L", "SPDIF R"), ("AS 1", "AS 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("PH 7", "PH 8"),
        ("SPDIF L", "SPDIF R"), ("AS 1", "AS 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8],
};
const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UcxIf1,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 18,
    min_outputs: 18,
    min_playback: 18,
    meter_len: Some(248),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::UcIi,
    model_name: "Fireface UC II",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Word Clock", "SPDIF In", "Optical In"],
    preamps: super::ucx_ii::PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([9, 7, 6]),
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
    midi_ports: 1,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 18);
        assert_eq!(CHANNELS.output_pair_count(), 9);
        assert_eq!(CHANNELS.playback_pairs.len(), 9);
    }

    #[test]
    fn inputs_3_and_4_are_instrument_inputs() {
        use crate::channel::ChannelType;
        assert_eq!(CHANNELS.inputs[2].channel_type, ChannelType::Instrument);
        assert_eq!(CHANNELS.inputs[3].channel_type, ChannelType::Instrument);
        for input in &CHANNELS.inputs[4..8] {
            assert_eq!(input.channel_type, ChannelType::Line);
        }
    }

    #[test]
    fn present_counts_fall_by_rate_band() {
        // Decoded channel-model table: 18/14/12 per family.
        for (rate, expected) in [(48_000u32, 18usize), (96_000, 14), (192_000, 12)] {
            let counts = super::PROFILE.present_counts_at(rate);
            assert_eq!(counts.inputs, expected, "rate {rate}");
            assert_eq!(counts.output_pairs * 2, expected, "rate {rate}");
            assert_eq!(counts.playback_pairs * 2, expected, "rate {rate}");
        }
    }
}
