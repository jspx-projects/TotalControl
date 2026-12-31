//! MADIface XT device profile (TotalMix FX product 0x08).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! fallback law (196 inputs / 198 playback / 198 outputs at 1x
//! on the USB 3.0 personality, USB product `0x3fca`). The USB 2.0
//! personality (USB product `0x3fcb`) carries its own profile
//! below (68/70/70 at 1x): the two personalities share the mixer
//! product and settings class, and selection is by USB product
//! id.
//! The settings class is CHM, shared with the MADIface USB, the
//! Digiface USB and the USB.MADI. Inputs 0 and 1 are the mic/line
//! preamps; the range law caps their gain at 60 dB up to firmware
//! version 0x34 and 75 dB from version 0x35, step 1 dB. The input
//! capability mask carries the phantom and AutoSet bits on those
//! inputs and no pad, instrument or level bit. Channel names are
//! the factory display names (Mic 1/2, AES L/R, then generated
//! MADI bank-index names; outputs AN 1/2, AES L/R, PH L/R, then
//! the same generated names). No kernel driver binds the USB 3.0
//! personality yet; this profile is reachable through the mock
//! simulation only. The USB 2.0 personality below is kernel-bound.

use crate::profile::{ChannelTable, DeviceProfile, GainMax, LayoutSpec, MeterLayout, MeterSpec,
    Operation, OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode};
use super::digiface_usb::{GLOBALS, OUTPUT_OPS, PLAYBACK_OPS};

pub(crate) const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Gain,
        Operation::Phantom,
        Operation::Autoset,
    ],
    &[Operation::Gain],
);

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("Mic 1", Mic), ("Mic 2", Mic), ("AES L", SPDIF), ("AES R", SPDIF),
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
        ("M2-1", Madi), ("M2-2", Madi), ("M2-3", Madi), ("M2-4", Madi),
        ("M2-5", Madi), ("M2-6", Madi), ("M2-7", Madi), ("M2-8", Madi),
        ("M2-9", Madi), ("M2-10", Madi), ("M2-11", Madi), ("M2-12", Madi),
        ("M2-13", Madi), ("M2-14", Madi), ("M2-15", Madi), ("M2-16", Madi),
        ("M2-17", Madi), ("M2-18", Madi), ("M2-19", Madi), ("M2-20", Madi),
        ("M2-21", Madi), ("M2-22", Madi), ("M2-23", Madi), ("M2-24", Madi),
        ("M2-25", Madi), ("M2-26", Madi), ("M2-27", Madi), ("M2-28", Madi),
        ("M2-29", Madi), ("M2-30", Madi), ("M2-31", Madi), ("M2-32", Madi),
        ("M2-33", Madi), ("M2-34", Madi), ("M2-35", Madi), ("M2-36", Madi),
        ("M2-37", Madi), ("M2-38", Madi), ("M2-39", Madi), ("M2-40", Madi),
        ("M2-41", Madi), ("M2-42", Madi), ("M2-43", Madi), ("M2-44", Madi),
        ("M2-45", Madi), ("M2-46", Madi), ("M2-47", Madi), ("M2-48", Madi),
        ("M2-49", Madi), ("M2-50", Madi), ("M2-51", Madi), ("M2-52", Madi),
        ("M2-53", Madi), ("M2-54", Madi), ("M2-55", Madi), ("M2-56", Madi),
        ("M2-57", Madi), ("M2-58", Madi), ("M2-59", Madi), ("M2-60", Madi),
        ("M2-61", Madi), ("M2-62", Madi), ("M2-63", Madi), ("M2-64", Madi),
        ("M3-1", Madi), ("M3-2", Madi), ("M3-3", Madi), ("M3-4", Madi),
        ("M3-5", Madi), ("M3-6", Madi), ("M3-7", Madi), ("M3-8", Madi),
        ("M3-9", Madi), ("M3-10", Madi), ("M3-11", Madi), ("M3-12", Madi),
        ("M3-13", Madi), ("M3-14", Madi), ("M3-15", Madi), ("M3-16", Madi),
        ("M3-17", Madi), ("M3-18", Madi), ("M3-19", Madi), ("M3-20", Madi),
        ("M3-21", Madi), ("M3-22", Madi), ("M3-23", Madi), ("M3-24", Madi),
        ("M3-25", Madi), ("M3-26", Madi), ("M3-27", Madi), ("M3-28", Madi),
        ("M3-29", Madi), ("M3-30", Madi), ("M3-31", Madi), ("M3-32", Madi),
        ("M3-33", Madi), ("M3-34", Madi), ("M3-35", Madi), ("M3-36", Madi),
        ("M3-37", Madi), ("M3-38", Madi), ("M3-39", Madi), ("M3-40", Madi),
        ("M3-41", Madi), ("M3-42", Madi), ("M3-43", Madi), ("M3-44", Madi),
        ("M3-45", Madi), ("M3-46", Madi), ("M3-47", Madi), ("M3-48", Madi),
        ("M3-49", Madi), ("M3-50", Madi), ("M3-51", Madi), ("M3-52", Madi),
        ("M3-53", Madi), ("M3-54", Madi), ("M3-55", Madi), ("M3-56", Madi),
        ("M3-57", Madi), ("M3-58", Madi), ("M3-59", Madi), ("M3-60", Madi),
        ("M3-61", Madi), ("M3-62", Madi), ("M3-63", Madi), ("M3-64", Madi),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("AES L", "AES R"), ("PH L", "PH R"), ("M1-1", "M1-2"),
        ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"),
        ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"),
        ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"),
        ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"),
        ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"),
        ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"),
        ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"),
        ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"), ("M2-1", "M2-2"),
        ("M2-3", "M2-4"), ("M2-5", "M2-6"), ("M2-7", "M2-8"), ("M2-9", "M2-10"),
        ("M2-11", "M2-12"), ("M2-13", "M2-14"), ("M2-15", "M2-16"), ("M2-17", "M2-18"),
        ("M2-19", "M2-20"), ("M2-21", "M2-22"), ("M2-23", "M2-24"), ("M2-25", "M2-26"),
        ("M2-27", "M2-28"), ("M2-29", "M2-30"), ("M2-31", "M2-32"), ("M2-33", "M2-34"),
        ("M2-35", "M2-36"), ("M2-37", "M2-38"), ("M2-39", "M2-40"), ("M2-41", "M2-42"),
        ("M2-43", "M2-44"), ("M2-45", "M2-46"), ("M2-47", "M2-48"), ("M2-49", "M2-50"),
        ("M2-51", "M2-52"), ("M2-53", "M2-54"), ("M2-55", "M2-56"), ("M2-57", "M2-58"),
        ("M2-59", "M2-60"), ("M2-61", "M2-62"), ("M2-63", "M2-64"), ("M3-1", "M3-2"),
        ("M3-3", "M3-4"), ("M3-5", "M3-6"), ("M3-7", "M3-8"), ("M3-9", "M3-10"),
        ("M3-11", "M3-12"), ("M3-13", "M3-14"), ("M3-15", "M3-16"), ("M3-17", "M3-18"),
        ("M3-19", "M3-20"), ("M3-21", "M3-22"), ("M3-23", "M3-24"), ("M3-25", "M3-26"),
        ("M3-27", "M3-28"), ("M3-29", "M3-30"), ("M3-31", "M3-32"), ("M3-33", "M3-34"),
        ("M3-35", "M3-36"), ("M3-37", "M3-38"), ("M3-39", "M3-40"), ("M3-41", "M3-42"),
        ("M3-43", "M3-44"), ("M3-45", "M3-46"), ("M3-47", "M3-48"), ("M3-49", "M3-50"),
        ("M3-51", "M3-52"), ("M3-53", "M3-54"), ("M3-55", "M3-56"), ("M3-57", "M3-58"),
        ("M3-59", "M3-60"), ("M3-61", "M3-62"), ("M3-63", "M3-64"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AES L", "AES R"), ("PH L", "PH R"), ("M1-1", "M1-2"),
        ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"),
        ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"),
        ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"),
        ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"),
        ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"),
        ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"),
        ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"),
        ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"), ("M2-1", "M2-2"),
        ("M2-3", "M2-4"), ("M2-5", "M2-6"), ("M2-7", "M2-8"), ("M2-9", "M2-10"),
        ("M2-11", "M2-12"), ("M2-13", "M2-14"), ("M2-15", "M2-16"), ("M2-17", "M2-18"),
        ("M2-19", "M2-20"), ("M2-21", "M2-22"), ("M2-23", "M2-24"), ("M2-25", "M2-26"),
        ("M2-27", "M2-28"), ("M2-29", "M2-30"), ("M2-31", "M2-32"), ("M2-33", "M2-34"),
        ("M2-35", "M2-36"), ("M2-37", "M2-38"), ("M2-39", "M2-40"), ("M2-41", "M2-42"),
        ("M2-43", "M2-44"), ("M2-45", "M2-46"), ("M2-47", "M2-48"), ("M2-49", "M2-50"),
        ("M2-51", "M2-52"), ("M2-53", "M2-54"), ("M2-55", "M2-56"), ("M2-57", "M2-58"),
        ("M2-59", "M2-60"), ("M2-61", "M2-62"), ("M2-63", "M2-64"), ("M3-1", "M3-2"),
        ("M3-3", "M3-4"), ("M3-5", "M3-6"), ("M3-7", "M3-8"), ("M3-9", "M3-10"),
        ("M3-11", "M3-12"), ("M3-13", "M3-14"), ("M3-15", "M3-16"), ("M3-17", "M3-18"),
        ("M3-19", "M3-20"), ("M3-21", "M3-22"), ("M3-23", "M3-24"), ("M3-25", "M3-26"),
        ("M3-27", "M3-28"), ("M3-29", "M3-30"), ("M3-31", "M3-32"), ("M3-33", "M3-34"),
        ("M3-35", "M3-36"), ("M3-37", "M3-38"), ("M3-39", "M3-40"), ("M3-41", "M3-42"),
        ("M3-43", "M3-44"), ("M3-45", "M3-46"), ("M3-47", "M3-48"), ("M3-49", "M3-50"),
        ("M3-51", "M3-52"), ("M3-53", "M3-54"), ("M3-55", "M3-56"), ("M3-57", "M3-58"),
        ("M3-59", "M3-60"), ("M3-61", "M3-62"), ("M3-63", "M3-64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98],
};

/// USB 2.0 personality (USB product `0x3fcb`, driver model 5):
/// 68 inputs / 70 playback / 70 outputs at 1x. The wire counts
/// fall to 36/38 at 2x and 20/22 at 4x. Names are the first
/// 68/70 entries of the USB 3.0 tables: the mic pair, AES pair,
/// phones pair and the first generated MADI bank. The kernel
/// driver binds this personality on the MADI pitch transport
/// (audio, meters and the EP `0x0b`/`0x8a` word pair); the
/// queued mixer backend serves it. Hardware stream-open
/// confirmation is pending.
pub const CHANNELS_USB2: ChannelTable = crate::channel_table! {
    inputs: [
        ("Mic 1", Mic), ("Mic 2", Mic), ("AES L", SPDIF), ("AES R", SPDIF),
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
        ("AN 1", "AN 2"), ("AES L", "AES R"), ("PH L", "PH R"), ("M1-1", "M1-2"),
        ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"),
        ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"),
        ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"),
        ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"),
        ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"),
        ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"),
        ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"),
        ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AES L", "AES R"), ("PH L", "PH R"), ("M1-1", "M1-2"),
        ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"), ("M1-9", "M1-10"),
        ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"), ("M1-17", "M1-18"),
        ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"), ("M1-25", "M1-26"),
        ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"), ("M1-33", "M1-34"),
        ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"), ("M1-41", "M1-42"),
        ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"), ("M1-49", "M1-50"),
        ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"), ("M1-57", "M1-58"),
        ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34],
};

const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: GainMax::VersionGated { threshold: 0x35, below: 60.0, at_or_above: 75.0 },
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
        gain_max: GainMax::VersionGated { threshold: 0x35, below: 60.0, at_or_above: 75.0 },
        gain_step: 1.0,
        phantom: true,
        pad: false,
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

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 196,
    min_outputs: 198,
    min_playback: 198,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::MadifaceXt,
    model_name: "MADIface XT",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Word", "AES", "MADI 1", "MADI 2", "MADI 3"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([99, 51, 27]),
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: false,
    dsp: false,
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

const REQUIRES_USB2: Requirements = Requirements {
    min_inputs: 68,
    min_outputs: 70,
    min_playback: 70,
    meter_len: None,
};

pub const PROFILE_USB2: DeviceProfile = DeviceProfile {
    id: ProfileId::MadifaceXtUsb2,
    model_name: "MADIface XT (USB2)",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS_USB2,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Word", "AES", "MADI 1", "MADI 2", "MADI 3"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([35, 19, 11]),
    requires: REQUIRES_USB2,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: false,
    dsp: false,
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
    use super::{CHANNELS, CHANNELS_USB2};

    #[test]
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 196);
        assert_eq!(CHANNELS.output_pair_count(), 99);
        assert_eq!(CHANNELS.playback_pairs.len(), 99);
    }

    #[test]
    fn usb2_topology_counts() {
        assert_eq!(CHANNELS_USB2.input_count(), 68);
        assert_eq!(CHANNELS_USB2.output_pair_count(), 35);
        assert_eq!(CHANNELS_USB2.playback_pairs.len(), 35);
    }
}
