//! MADIface USB device profile (TotalMix FX product 0x09).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (128/128/128 at 1x, falling to 32 at 4x). The settings class is
//! CHM, shared with the Digiface USB. Every channel name is
//! generated (MADI bank-index form: M1-1..M2-64 at 1x). No channel
//! carries a preamp. Operations are the Digiface USB sibling set,
//! provisional. Record arm is false. The kernel binds the USB 2.0
//! personality (USB product `0x3fcc`) on the pitch transport with
//! verbatim queued words; this profile is also reachable through
//! the mock simulation. The profile meter length stays unset.

use crate::profile::{
    ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, PreampSpec, ProfileId,
    ReadPolicy, Requirements, RoutingMode,
};
use super::digiface_usb::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};
pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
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
    ],
    outputs: [
        ("M1-1", "M1-2"), ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"),
        ("M1-9", "M1-10"), ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"),
        ("M1-17", "M1-18"), ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"),
        ("M1-25", "M1-26"), ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"),
        ("M1-33", "M1-34"), ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"),
        ("M1-41", "M1-42"), ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"),
        ("M1-49", "M1-50"), ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"),
        ("M1-57", "M1-58"), ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"),
        ("M2-1", "M2-2"), ("M2-3", "M2-4"), ("M2-5", "M2-6"), ("M2-7", "M2-8"),
        ("M2-9", "M2-10"), ("M2-11", "M2-12"), ("M2-13", "M2-14"), ("M2-15", "M2-16"),
        ("M2-17", "M2-18"), ("M2-19", "M2-20"), ("M2-21", "M2-22"), ("M2-23", "M2-24"),
        ("M2-25", "M2-26"), ("M2-27", "M2-28"), ("M2-29", "M2-30"), ("M2-31", "M2-32"),
        ("M2-33", "M2-34"), ("M2-35", "M2-36"), ("M2-37", "M2-38"), ("M2-39", "M2-40"),
        ("M2-41", "M2-42"), ("M2-43", "M2-44"), ("M2-45", "M2-46"), ("M2-47", "M2-48"),
        ("M2-49", "M2-50"), ("M2-51", "M2-52"), ("M2-53", "M2-54"), ("M2-55", "M2-56"),
        ("M2-57", "M2-58"), ("M2-59", "M2-60"), ("M2-61", "M2-62"), ("M2-63", "M2-64"),
    ],
    playback: [
        ("M1-1", "M1-2"), ("M1-3", "M1-4"), ("M1-5", "M1-6"), ("M1-7", "M1-8"),
        ("M1-9", "M1-10"), ("M1-11", "M1-12"), ("M1-13", "M1-14"), ("M1-15", "M1-16"),
        ("M1-17", "M1-18"), ("M1-19", "M1-20"), ("M1-21", "M1-22"), ("M1-23", "M1-24"),
        ("M1-25", "M1-26"), ("M1-27", "M1-28"), ("M1-29", "M1-30"), ("M1-31", "M1-32"),
        ("M1-33", "M1-34"), ("M1-35", "M1-36"), ("M1-37", "M1-38"), ("M1-39", "M1-40"),
        ("M1-41", "M1-42"), ("M1-43", "M1-44"), ("M1-45", "M1-46"), ("M1-47", "M1-48"),
        ("M1-49", "M1-50"), ("M1-51", "M1-52"), ("M1-53", "M1-54"), ("M1-55", "M1-56"),
        ("M1-57", "M1-58"), ("M1-59", "M1-60"), ("M1-61", "M1-62"), ("M1-63", "M1-64"),
        ("M2-1", "M2-2"), ("M2-3", "M2-4"), ("M2-5", "M2-6"), ("M2-7", "M2-8"),
        ("M2-9", "M2-10"), ("M2-11", "M2-12"), ("M2-13", "M2-14"), ("M2-15", "M2-16"),
        ("M2-17", "M2-18"), ("M2-19", "M2-20"), ("M2-21", "M2-22"), ("M2-23", "M2-24"),
        ("M2-25", "M2-26"), ("M2-27", "M2-28"), ("M2-29", "M2-30"), ("M2-31", "M2-32"),
        ("M2-33", "M2-34"), ("M2-35", "M2-36"), ("M2-37", "M2-38"), ("M2-39", "M2-40"),
        ("M2-41", "M2-42"), ("M2-43", "M2-44"), ("M2-45", "M2-46"), ("M2-47", "M2-48"),
        ("M2-49", "M2-50"), ("M2-51", "M2-52"), ("M2-53", "M2-54"), ("M2-55", "M2-56"),
        ("M2-57", "M2-58"), ("M2-59", "M2-60"), ("M2-61", "M2-62"), ("M2-63", "M2-64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63],
};
const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 128,
    min_outputs: 128,
    min_playback: 128,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::MadifaceUsb,
    model_name: "MADIface USB",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Optical", "BNC In"],
    preamps: &[],
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([64, 32, 16]),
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
    midi_ports: 0,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 128);
        assert_eq!(CHANNELS.output_pair_count(), 64);
        assert_eq!(CHANNELS.playback_pairs.len(), 64);
    }
}
