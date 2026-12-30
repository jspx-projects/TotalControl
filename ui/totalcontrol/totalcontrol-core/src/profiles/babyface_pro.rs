//! Babyface Pro device profile (TotalMix FX product 0x1b).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (12 inputs / 12 playback / 12 outputs at 1x). The settings class is
//! the shared UC/Babyface-classic class. Channel names and types follow
//! the upstream Babyface Pro FS topology (AN 1/2 mic, Instr. 3/4
//! instrument). Channel names are the TotalMix FX factory display
//! names (branch B of `FUN_14005e140`, tables `DAT_1401987e0` input /
//! `DAT_14017f420` output, shared with the Babyface Pro FX).
//! Operations follow the shared CUCBF class of the Babyface classic:
//! no EQ and no Dynamics despite bit 8 in the capability mask.
//! The kernel driver binds this product (USB `0x3fc0`, IF5 default and
//! ISO IF0); the shared UcBf backend serves it experimentally. The
//! protocol law is in `docs/spec/BABYFACE-PRO-PROTOCOL-SPEC.md`.

use crate::channel::ChannelType;
use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode,
};

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic),
        ("AN 2", Mic),
        ("Instr. 3", Instrument),
        ("Instr. 4", Instrument),
        ("AS 1", ADAT),
        ("AS 2", ADAT),
        ("ADAT 3", ADAT),
        ("ADAT 4", ADAT),
        ("ADAT 5", ADAT),
        ("ADAT 6", ADAT),
        ("ADAT 7", ADAT),
        ("ADAT 8", ADAT),
    ],
    outputs: [
        ("AN 1", "AN 2"),
        ("PH 3", "PH 4"),
        ("AS 1", "AS 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    playback: [
        ("AN 1", "AN 2"),
        ("PH 3", "PH 4"),
        ("AS 1", "AS 2"),
        ("ADAT 3", "ADAT 4"),
        ("ADAT 5", "ADAT 6"),
        ("ADAT 7", "ADAT 8"),
    ],
    order: &[0, 1, 2, 3, 4, 5],
};

pub(crate) const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Gain,
        Operation::Phantom,
        Operation::Pad,
    ],
    &[Operation::Gain],
);

pub(crate) const PLAYBACK_OPS: OperationSet = OperationSet::new(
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

pub(crate) const OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Balance,
        Operation::Mute,
        Operation::Name,
        Operation::Loopback,
    ],
    &[Operation::Volume],
);

pub(crate) const GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        // The settings law for internal type 13 carries the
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

/// Preamp gain ranges from the TMFX range law `FUN_14005dc90`
/// (case 0x1b/0x1d/0x2b, shared with the Babyface Pro FX):
/// ch 0-1 max 65 step 1, ch 2-3 max 9 step 0.5, min 0 throughout.
/// The model-layer read gate accepts gain, phantom and pad on
/// inputs 0..1 and gain and the reference level on inputs 2..3, so
/// every row reads from the device. No instrument write position is
/// decoded for this product; bits 2/3 of the switch word carry the
/// reference level.
pub(crate) const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
        gain_step: 1.0,
        phantom: true,
        pad: true,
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
        pad: true,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(9.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: true,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(9.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: true,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::BabyfaceProExpanded,
    hardware: true,
    playback: false,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 12,
    min_outputs: 12,
    min_playback: 12,
    meter_len: Some(480),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::BabyfacePro,
    model_name: "Babyface Pro",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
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
    midi_ports: 1,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;
    use crate::channel::ChannelType;

    #[test]
    fn topology_is_twelve_by_twelve_by_twelve() {
        assert_eq!(CHANNELS.input_count(), 12);
        assert_eq!(CHANNELS.output_pair_count(), 6);
        assert_eq!(CHANNELS.playback_pairs.len(), 6);
    }

    #[test]
    fn inputs_3_and_4_are_instrument_inputs() {
        assert_eq!(CHANNELS.inputs[0].channel_type, ChannelType::Mic);
        assert_eq!(CHANNELS.inputs[2].channel_type, ChannelType::Instrument);
        assert_eq!(CHANNELS.inputs[3].channel_type, ChannelType::Instrument);
    }
}
