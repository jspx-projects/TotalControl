//! Fireface UCX II device profile (TotalMix FX product 0x25).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (20/20/20 at 1x). The settings class is the USBH19 class, not the
//! UCX class. Channel structure by port: 8 analog inputs (2 mic/line
//! preamps, 6 line), SPDIF coax pair, AES pair, one ADAT port of 8;
//! outputs are 6 rear line outs, phones L/R, SPDIF, AES and ADAT.
//! Channel names are the TotalMix FX factory display names (branch B
//! of `FUN_14005e140`, asm-verified tables `0x140199460` input /
//! `0x1401a8b60` output). Operations are the UCX sibling
//! set, provisional until the per-product capability-mask bits are
//! differential-decoded. The kernel binds this unit on the interrupt
//! transport (interface 5); hardware stream-open confirmation is
//! pending.

use crate::profile::{
    ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, Operation, OperationSet,
    PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode,
};

use super::ufx::{GLOBALS, OUTPUT_OPS, PLAYBACK_OPS};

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
        Operation::Dynamics,
        Operation::FxSend,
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

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("Analog 1", Mic),
        ("Analog 2", Mic),
        ("Analog 3", Instrument),
        ("Analog 4", Instrument),
        ("Analog 5", Line),
        ("Analog 6", Line),
        ("Analog 7", Line),
        ("Analog 8", Line),
        ("SPDIF L", SPDIF),
        ("SPDIF R", SPDIF),
        ("AES L", SPDIF),
        ("AES R", SPDIF),
        ("ADAT 1", ADAT),
        ("ADAT 2", ADAT),
        ("ADAT 3", ADAT),
        ("ADAT 4", ADAT),
        ("ADAT 5", ADAT),
        ("ADAT 6", ADAT),
        ("ADAT 7", ADAT),
        ("ADAT 8", ADAT),
    ],
    outputs: [
        ("Analog 1", "Analog 2"),
        ("Analog 3", "Analog 4"),
        ("Analog 5", "Analog 6"),
        ("Phones L", "Phones R"),
        ("SPDIF L", "SPDIF R"),
        ("AES L", "AES R"),
        ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    playback: [
        ("Analog 1", "Analog 2"),
        ("Analog 3", "Analog 4"),
        ("Analog 5", "Analog 6"),
        ("Phones L", "Phones R"),
        ("SPDIF L", "SPDIF R"),
        ("AES L", "AES R"),
        ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
};

/// Preamp rows for the eight analog inputs. Gain range from the TMFX
/// range law `FUN_14005dc90` (case 0x24/0x25: ch 0-1 max 75 step 1,
/// unconditional; ch 2-7 max 12 step 0.5 below version 0x19 and max
/// 24 step 0.5 from version 0x19, a version-gated maximum). The
/// ch 0-1 input mask carries the phantom bit (field 13) but no
/// instrument bit (field 14). The ch 2-3 mask carries the instrument
/// bit and the autoset bit (field 6); the ch 4-7 mask carries
/// neither. No row carries phantom or pad beyond ch 0-1.
pub(crate) const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: true,
        level: true,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: true,
        level: true,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 4,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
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
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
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
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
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
        gain_max: crate::profile::GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        },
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
    layout: MeterLayout::UcxIiRing,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 20,
    min_outputs: 20,
    min_playback: 20,
    meter_len: Some(272),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::UcxIi,
    model_name: "Fireface UCX II",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Word Clock", "SPDIF In", "AES In", "Optical In"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([10, 8, 7]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: true,
    dsp: true,
    record_arm: true,
    balance_derived: false,
    line_in_ref_split: true,
    ref_level_without_input_level: false,
    equal_power_pan_only: false,
    output_strip_level_is_ref_code: true,
    midi_ports: 2,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_is_twenty_by_twenty_by_twenty() {
        assert_eq!(CHANNELS.input_count(), 20);
        assert_eq!(CHANNELS.output_pair_count(), 10);
        assert_eq!(CHANNELS.playback_pairs.len(), 10);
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
        // Decoded channel-model table: 20/16/14 per family.
        for (rate, expected) in [(48_000u32, 20usize), (96_000, 16), (192_000, 14)] {
            let counts = super::PROFILE.present_counts_at(rate);
            assert_eq!(counts.inputs, expected, "rate {rate}");
            assert_eq!(counts.output_pairs * 2, expected, "rate {rate}");
            assert_eq!(counts.playback_pairs * 2, expected, "rate {rate}");
        }
    }

    #[test]
    fn preamp_rows_cover_eight_analog_inputs() {
        assert_eq!(super::PROFILE.preamps.len(), 8);
        // Inputs 0-1: fixed 75 dB on every version.
        for input in [0usize, 1] {
            for version in [None, Some(0x10), Some(0x40)] {
                assert_eq!(super::PROFILE.preamp_at(input, version).unwrap().gain_max_at(version), 75.0);
            }
        }
        // Inputs 2-7: gated at version 0x19 (12 below, 24 from).
        for input in 2..8usize {
            assert_eq!(
                super::PROFILE.preamp_at(input, Some(0x18)).unwrap().gain_max_at(Some(0x18)),
                12.0,
                "input {input}"
            );
            assert_eq!(
                super::PROFILE.preamp_at(input, Some(0x19)).unwrap().gain_max_at(Some(0x19)),
                24.0,
                "input {input}"
            );
            // No reported version resolves to the at-or-above branch.
            assert_eq!(
                super::PROFILE.preamp_at(input, None).unwrap().gain_max_at(None),
                24.0,
                "input {input}"
            );
            assert_eq!(super::PROFILE.preamp_at(input, None).unwrap().gain_step, 0.5, "input {input}");
        }
        // Instrument and autoset live on inputs 2-3 only.
        for input in 2..4usize {
            let row = super::PROFILE.preamp_at(input, None).unwrap();
            assert!(row.instrument && row.autoset, "input {input}");
        }
        for input in 4..8usize {
            let row = super::PROFILE.preamp_at(input, None).unwrap();
            assert!(!row.instrument && !row.autoset, "input {input}");
        }
    }
}
