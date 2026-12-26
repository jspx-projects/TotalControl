//! Fireface UCX profile — channel topology and card detection.
//!
//! The UCX has two different pair orders:
//!
//! - Hardware **outputs** are Phones-first, then AN1/2, AN3/4, AN5/6,
//!   SPDIF, AS 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8 (TotalControl's output row).
//! - **Software playback** follows TotalMix's own row: AN1/2, AN3/4,
//!   AN5/6, PH 7/8, SPDIF, AS 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8.
//!
//! "AS 1/2" is the first ADAT pair when the optical input is running SPDIF
//! (the optical input auto-detects); this unit is configured that way.
//! The label is therefore configuration-dependent and should eventually be
//! read back from the device state at open.
//!
//! The driver's matrix sources are 0–17 hardware inputs, 18–35 playback;
//! the output blocks are 0–17 in the hardware output pair order.

use crate::channel::ChannelType;
use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, InputSpec, LayoutSpec, MeterLayout,
    MeterSpec, Operation, OperationSet, OutputPairSpec, PreampSpec, ProfileId, ReadPolicy,
    Requirements, RoutingMode,
};

const fn pair(left: &'static str, right: &'static str, kind: ChannelType) -> OutputPairSpec {
    OutputPairSpec { left, right, kind }
}

/// Hardware output pairs in device block order, each with the
/// interconnect it carries.
const PAIRS: &[OutputPairSpec] = &[
    pair("PH 7", "PH 8", ChannelType::Phones),
    pair("AN 1", "AN 2", ChannelType::Line),
    pair("AN 3", "AN 4", ChannelType::Line),
    pair("AN 5", "AN 6", ChannelType::Line),
    pair("SPDIF L", "SPDIF R", ChannelType::SPDIF),
    pair("AS 1", "AS 2", ChannelType::ADAT),
    pair("ADAT 3", "ADAT 4", ChannelType::ADAT),
    pair("ADAT 5", "ADAT 6", ChannelType::ADAT),
    pair("ADAT 7", "ADAT 8", ChannelType::ADAT),
];

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("Mic 1", Mic),
        ("Mic 2", Mic),
        ("AN 3", Instrument),
        ("AN 4", Instrument),
        ("AN 5", Line),
        ("AN 6", Line),
        ("AN 7", Line),
        ("AN 8", Line),
        ("SPDIF L", SPDIF),
        ("SPDIF R", SPDIF),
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
    playback: [
        ("AN 1", "AN 2"),
        ("AN 3", "AN 4"),
        ("AN 5", "AN 6"),
        ("PH 7", "PH 8"),
        ("SPDIF L", "SPDIF R"),
        ("AS 1", "AS 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    order: &[1, 2, 3, 0, 4, 5, 6, 7, 8],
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
        Operation::FxSend,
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
        Operation::Dynamics,
        Operation::FxReturn,
        Operation::NoTrim,
        Operation::Loopback,
        Operation::TalkbackReceive,
        Operation::Cue,
        Operation::RefLevel,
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
        GlobalControl::EqForRecord,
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
        autoset: true,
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
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: true,
        level: true,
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
        instrument: true,
        level: true,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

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
    meter_len: Some(244),
};

pub const IF0: DeviceProfile = DeviceProfile {
    id: ProfileId::UcxIf0,
    model_name: "Fireface UCX",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "SPDIF Coaxial", "Optical", "Word Clock"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: Some(5),
    main_display_pairs: Some([9, 7, 6]),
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
    // Two logical MIDI ports (FIREFFACE-UCX-PROTOCOL-SPEC §2.5).
    midi_ports: 2,
    // Measured against the TotalMix FX load display at 44.1 kHz
    // (43 calibration states, 2026-12-26); see `DspWeights`.
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights {
        reverb: 16.9,
        echo: 0.03,
        dynamics: 2.716,
        eq: 1.842,
        auto_level: 2.804,
        low_cut_unit: 1.442,
    },
};

pub const IF5: DeviceProfile = DeviceProfile {
    id: ProfileId::UcxIf5,
    ..IF0
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;
    use crate::channel::ChannelType;

    #[test]
    fn inputs_3_and_4_are_instrument_inputs_not_line_inputs() {
        assert_eq!(CHANNELS.inputs[0].channel_type, ChannelType::Mic);
        assert_eq!(CHANNELS.inputs[1].channel_type, ChannelType::Mic);
        assert_eq!(CHANNELS.inputs[2].channel_type, ChannelType::Instrument);
        assert_eq!(CHANNELS.inputs[3].channel_type, ChannelType::Instrument);
        for input in &CHANNELS.inputs[4..8] {
            assert_eq!(input.channel_type, ChannelType::Line);
        }
    }

    #[test]
    fn totalmix_software_playback_row() {
        let names: Vec<&str> = CHANNELS.playback_pairs.iter().map(|p| p.left).collect();
        assert_eq!(
            names,
            ["AN 1", "AN 3", "AN 5", "PH 7", "SPDIF L", "AS 1", "ADAT 3", "ADAT 5", "ADAT 7"]
        );
    }

    #[test]
    fn totalmix_hardware_output_row() {
        // The display row skips the Phones block; TotalControl appends it last.
        assert_eq!(CHANNELS.output_order, &[1, 2, 3, 0, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn ucx_layout_and_main_display_presence_are_characterised() {
        // The captured unit reports layout 5 (`model+0xc`); that row scans
        // output pairs 0..6.
        assert_eq!(super::IF0.device_layout, Some(5));
        assert_eq!(super::IF0.main_display_pairs, Some([9, 7, 6]));
    }

    #[test]
    fn ucx_capabilities_match_the_shared_width_ms_and_pitch_paths() {
        let caps = super::IF0.capabilities();
        assert!(caps.channel_width);
        assert!(caps.ms_proc);
        assert!(caps.pitch);
    }
}
