//! MADIface Pro device profile (TotalMix FX product 0x1d).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (68/68/68 at 1x). The settings class is CUCBF, shared with the
//! UC, Babyface-classic and Babyface Pro; the cell setter delegates
//! to the queued setter for this product only. Channel names: the
//! first four follow the Babyface Pro tables (AN 1/2, Instr. 3/4 in;
//! PH 3/4 out), the remaining 64 channels take the generated MADI
//! names (M1-1..M1-64 at 1x). Preamp rows share the Babyface Pro
//! gain law, but inputs 2/3 carry the instrument switch this
//! product decodes. Operations are the Babyface Pro sibling set
//! plus that instrument operation: no EQ and no Dynamics in this
//! class. Record arm is false.
//! The kernel driver binds this product; the packed backend serves
//! it on the queued cell law, send-only.

use crate::profile::{
    ChannelTable, DeviceProfile, GlobalControl, GlobalSet, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode,
};
use super::babyface_pro::PLAYBACK_OPS;

const GLOBALS: GlobalSet = GlobalSet::new(
    &[GlobalControl::ClockSource, GlobalControl::SampleRate],
    &[],
);
pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic), ("AN 2", Mic), ("Instr. 3", Instrument), ("Instr. 4", Instrument),
        ("M1-1", Madi), ("M1-2", Madi), ("M1-3", Madi), ("M1-4", Madi),
        ("M1-5", Madi), ("M1-6", Madi), ("M1-7", Madi), ("M1-8", Madi),
        ("M1-9", Madi), ("M1-10", Madi), ("M1-11", Madi), ("M1-12", Madi),
        ("M1-13", Madi), ("M1-14", Madi), ("M1-15", Madi), ("M1-16", Madi),
        ("M1-17", Madi), ("M1-18", Madi), ("M1-19", Madi), ("M1-20", Madi),
        ("M1-21", Madi), ("M1-22", Madi), ("M1-23", Madi), ("M1-24", Madi),
        ("M1-25", Madi), ("M1-26", Madi), ("M1-27", Madi), ("M1-28", Madi),
        ("M1-29", Madi), ("M1-30", Madi), ("M1-31", Madi), ("M1-32", Madi),
        ("M1-33", Madi), ("M1-34", Madi), ("M1-35", Madi), ("M1-36", Madi),
        ("M1-37", Madi), ("M1-38", Madi), ("M1-39", Madi), ("M1-40", Madi),
        ("M1-41", Madi), ("M1-42", Madi), ("M1-43", Madi), ("M1-44", Madi),
        ("M1-45", Madi), ("M1-46", Madi), ("M1-47", Madi), ("M1-48", Madi),
        ("M1-49", Madi), ("M1-50", Madi), ("M1-51", Madi), ("M1-52", Madi),
        ("M1-53", Madi), ("M1-54", Madi), ("M1-55", Madi), ("M1-56", Madi),
        ("M1-57", Madi), ("M1-58", Madi), ("M1-59", Madi), ("M1-60", Madi),
        ("M1-61", Madi), ("M1-62", Madi), ("M1-63", Madi), ("M1-64", Madi),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("PH 3", "PH 4"), ("M1-1", "M1-2"), ("M1-3", "M1-4"),
        ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"), ("M1-11", "M1-12"),
        ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"), ("M1-19", "M1-20"),
        ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"), ("M1-27", "M1-28"),
        ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"), ("M1-35", "M1-36"),
        ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"), ("M1-43", "M1-44"),
        ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"), ("M1-51", "M1-52"),
        ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"), ("M1-59", "M1-60"),
        ("M1-61", "M1-62"), ("M1-63", "M1-64"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("PH 3", "PH 4"), ("M1-1", "M1-2"), ("M1-3", "M1-4"),
        ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"), ("M1-11", "M1-12"),
        ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"), ("M1-19", "M1-20"),
        ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"), ("M1-27", "M1-28"),
        ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"), ("M1-35", "M1-36"),
        ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"), ("M1-43", "M1-44"),
        ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"), ("M1-51", "M1-52"),
        ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"), ("M1-59", "M1-60"),
        ("M1-61", "M1-62"), ("M1-63", "M1-64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33],
};
const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 68,
    min_outputs: 68,
    min_playback: 68,
    meter_len: None,
};

/// MADIface Pro input operations. Unlike the Babyface Pro, this
/// product carries a decoded instrument write position (register
/// `0x12` bits 2/3), so it keeps the instrument operation the
/// Babyface Pro profile dropped.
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
        Operation::Pad,
        Operation::Instrument,
    ],
    &[Operation::Gain],
);

/// MADIface Pro output operations (the Babyface Pro set without
/// loopback: the loopback flag map is a Babyface Pro law).
const OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Balance,
        Operation::Mute,
        Operation::Name,
    ],
    &[Operation::Volume],
);

/// MADIface Pro preamp rows: the Babyface Pro gain law, but inputs
/// 2/3 carry the instrument switch and no reference-level picker.
const PREAMPS: &[PreampSpec] = &[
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
        instrument: true,
        level: false,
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
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::MadifacePro,
    model_name: "MADIface Pro",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Optical"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([34, 18, 10]),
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
    midi_ports: 0,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 68);
        assert_eq!(CHANNELS.output_pair_count(), 34);
        assert_eq!(CHANNELS.playback_pairs.len(), 34);
    }
}
