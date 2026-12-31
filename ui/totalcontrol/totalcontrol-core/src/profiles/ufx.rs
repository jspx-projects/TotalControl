//! Fireface UFX device profile (TotalMix FX product 0x04).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (30 inputs / 30 playback / 30 outputs at 1x). The settings class is
//! shared with the UCX (product 0x06). Channel structure by port:
//! 12 analog inputs (4 mic/instrument preamps, 4 line, 4 mic/instrument),
//! AES pair, two ADAT ports of 8; outputs are 8 rear line outs, two
//! phones pairs (9/10, 11/12), AES and the two ADAT ports. Channel
//! names are the TotalMix FX factory display names (branch B of the
//! mono name function `FUN_14005e140`, tables `DAT_1401b1030` input /
//! `DAT_140191290` output, shared with the UFX II).
//! Operations are the UCX sibling set, provisional until the
//! per-product capability-mask bits are differential-decoded.
//! The kernel driver binds this product on interrupt interface 5
//! with the packed backend; hardware stream-open confirmation is
//! pending.

use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode,
};

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic),
        ("AN 2", Mic),
        ("AN 3", Mic),
        ("AN 4", Mic),
        ("AN 5", Line),
        ("AN 6", Line),
        ("AN 7", Line),
        ("AN 8", Line),
        ("Mic 9", Mic),
        ("Mic 10", Mic),
        ("Mic 11", Mic),
        ("Mic 12", Mic),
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
        ("ADAT 9", ADAT),
        ("ADAT 10", ADAT),
        ("ADAT 11", ADAT),
        ("ADAT 12", ADAT),
        ("ADAT 13", ADAT),
        ("ADAT 14", ADAT),
        ("ADAT 15", ADAT),
        ("ADAT 16", ADAT),
    ],
    outputs: [
        ("AN 1", "AN 2"),
        ("AN 3", "AN 4"),
        ("AN 5", "AN 6"),
        ("AN 7", "AN 8"),
        ("PH 9", "PH 10"),
        ("PH 11", "PH 12"),
        ("AES L", "AES R"),
        ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
        ("ADAT 9", "ADAT 10"),
        ("ADAT 11", "ADAT 12"),
        ("ADAT 13", "ADAT 14"),
        ("ADAT 15", "ADAT 16"),
    ],
    playback: [
        ("AN 1", "AN 2"),
        ("AN 3", "AN 4"),
        ("AN 5", "AN 6"),
        ("AN 7", "AN 8"),
        ("PH 9", "PH 10"),
        ("PH 11", "PH 12"),
        ("AES L", "AES R"),
        ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
        ("ADAT 9", "ADAT 10"),
        ("ADAT 11", "ADAT 12"),
        ("ADAT 13", "ADAT 14"),
        ("ADAT 15", "ADAT 16"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
};

pub(crate) const INPUT_OPS: OperationSet = OperationSet::new(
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
        Operation::Autoset,
    ],
    &[Operation::Gain],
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
        Operation::FxSend,
        Operation::Width,
        Operation::Ms,
    ],
    &[],
);

pub(crate) const OUTPUT_OPS: OperationSet = OperationSet::new(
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

pub(crate) const GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::WordClockTermination,
        // No EqForRecord global stands in this shared set: the
        // packed setter implements EQ for Record only on the
        // Babyface Pro FX (product 0x2b), whose capability derives
        // by profile id in `capabilities()`. Carrying the global
        // here would offer the row on every profile sharing the
        // set (UFX, Fireface 802, UCX II, UFX II, UFX III, UFX+)
        // with no write behind it.
        GlobalControl::Talkback,
        GlobalControl::Dim,
        GlobalControl::SpeakerB,
        GlobalControl::Mono,
        GlobalControl::Pitch,
    ],
    &[],
);

/// Preamp rows: inputs 1-4 and 9-12 carry gain. Ranges follow the TMFX
/// range law `FUN_14005dc90` (UFX case 4: ch 8-11 explicit max 65 step 1;
/// all other channels take the 65/1 default). Presence on ch 0-7 still
/// rests on the port structure; the mask carries gain bits only on
/// ch 8-11 and the resolver type words are runtime values.
pub(crate) const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: false,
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
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 8,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 9,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 10,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 11,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UfxVerbatim,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 30,
    min_outputs: 30,
    min_playback: 30,
    meter_len: Some(392),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::Ufx,
    model_name: "Fireface UFX",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "AES", "ADAT 1", "ADAT 2", "Word Clock"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([15, 11, 9]),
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
    output_strip_level_is_ref_code: false,
    midi_ports: 2,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_is_thirty_by_thirty_by_thirty() {
        assert_eq!(CHANNELS.input_count(), 30);
        assert_eq!(CHANNELS.output_pair_count(), 15);
        assert_eq!(CHANNELS.playback_pairs.len(), 15);
    }
}
