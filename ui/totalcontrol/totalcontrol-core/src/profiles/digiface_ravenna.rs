//! Digiface Ravenna device profile (TotalMix FX product 0x27).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (128 inputs / 128 playback / 130 outputs at 1x; the two extra
//! outputs are the phones pair). The settings class is CDF.
//! Channel names are generated (RA 1..RA 128). No channel carries a
//! preamp. Operations are the Digiface USB sibling set,
//! provisional. Record arm is not established for this class and is
//! carried as false. The kernel binds the USB 2.0 personality
//! (USB product `0x3f8a`) at alternate 1 and the USB 3.0
//! personality (`0x3f8b`) at alternate 2 on the pitch transport
//! with verbatim queued words; hardware stream-open confirmation
//! is pending for both. This profile is also reachable through
//! the mock simulation. The profile meter length stays unset.

use crate::profile::{
    ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, PreampSpec, ProfileId,
    ReadPolicy, Requirements, RoutingMode,
};
use super::digiface_usb::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};
pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("RA 1", Network), ("RA 2", Network), ("RA 3", Network), ("RA 4", Network),
        ("RA 5", Network), ("RA 6", Network), ("RA 7", Network), ("RA 8", Network),
        ("RA 9", Network), ("RA 10", Network), ("RA 11", Network), ("RA 12", Network),
        ("RA 13", Network), ("RA 14", Network), ("RA 15", Network), ("RA 16", Network),
        ("RA 17", Network), ("RA 18", Network), ("RA 19", Network), ("RA 20", Network),
        ("RA 21", Network), ("RA 22", Network), ("RA 23", Network), ("RA 24", Network),
        ("RA 25", Network), ("RA 26", Network), ("RA 27", Network), ("RA 28", Network),
        ("RA 29", Network), ("RA 30", Network), ("RA 31", Network), ("RA 32", Network),
        ("RA 33", Network), ("RA 34", Network), ("RA 35", Network), ("RA 36", Network),
        ("RA 37", Network), ("RA 38", Network), ("RA 39", Network), ("RA 40", Network),
        ("RA 41", Network), ("RA 42", Network), ("RA 43", Network), ("RA 44", Network),
        ("RA 45", Network), ("RA 46", Network), ("RA 47", Network), ("RA 48", Network),
        ("RA 49", Network), ("RA 50", Network), ("RA 51", Network), ("RA 52", Network),
        ("RA 53", Network), ("RA 54", Network), ("RA 55", Network), ("RA 56", Network),
        ("RA 57", Network), ("RA 58", Network), ("RA 59", Network), ("RA 60", Network),
        ("RA 61", Network), ("RA 62", Network), ("RA 63", Network), ("RA 64", Network),
        ("RA 65", Network), ("RA 66", Network), ("RA 67", Network), ("RA 68", Network),
        ("RA 69", Network), ("RA 70", Network), ("RA 71", Network), ("RA 72", Network),
        ("RA 73", Network), ("RA 74", Network), ("RA 75", Network), ("RA 76", Network),
        ("RA 77", Network), ("RA 78", Network), ("RA 79", Network), ("RA 80", Network),
        ("RA 81", Network), ("RA 82", Network), ("RA 83", Network), ("RA 84", Network),
        ("RA 85", Network), ("RA 86", Network), ("RA 87", Network), ("RA 88", Network),
        ("RA 89", Network), ("RA 90", Network), ("RA 91", Network), ("RA 92", Network),
        ("RA 93", Network), ("RA 94", Network), ("RA 95", Network), ("RA 96", Network),
        ("RA 97", Network), ("RA 98", Network), ("RA 99", Network), ("RA 100", Network),
        ("RA 101", Network), ("RA 102", Network), ("RA 103", Network), ("RA 104", Network),
        ("RA 105", Network), ("RA 106", Network), ("RA 107", Network), ("RA 108", Network),
        ("RA 109", Network), ("RA 110", Network), ("RA 111", Network), ("RA 112", Network),
        ("RA 113", Network), ("RA 114", Network), ("RA 115", Network), ("RA 116", Network),
        ("RA 117", Network), ("RA 118", Network), ("RA 119", Network), ("RA 120", Network),
        ("RA 121", Network), ("RA 122", Network), ("RA 123", Network), ("RA 124", Network),
        ("RA 125", Network), ("RA 126", Network), ("RA 127", Network), ("RA 128", Network),
    ],
    outputs: [
        ("RA 1", "RA 2"), ("RA 3", "RA 4"), ("RA 5", "RA 6"), ("RA 7", "RA 8"),
        ("RA 9", "RA 10"), ("RA 11", "RA 12"), ("RA 13", "RA 14"), ("RA 15", "RA 16"),
        ("RA 17", "RA 18"), ("RA 19", "RA 20"), ("RA 21", "RA 22"), ("RA 23", "RA 24"),
        ("RA 25", "RA 26"), ("RA 27", "RA 28"), ("RA 29", "RA 30"), ("RA 31", "RA 32"),
        ("RA 33", "RA 34"), ("RA 35", "RA 36"), ("RA 37", "RA 38"), ("RA 39", "RA 40"),
        ("RA 41", "RA 42"), ("RA 43", "RA 44"), ("RA 45", "RA 46"), ("RA 47", "RA 48"),
        ("RA 49", "RA 50"), ("RA 51", "RA 52"), ("RA 53", "RA 54"), ("RA 55", "RA 56"),
        ("RA 57", "RA 58"), ("RA 59", "RA 60"), ("RA 61", "RA 62"), ("RA 63", "RA 64"),
        ("RA 65", "RA 66"), ("RA 67", "RA 68"), ("RA 69", "RA 70"), ("RA 71", "RA 72"),
        ("RA 73", "RA 74"), ("RA 75", "RA 76"), ("RA 77", "RA 78"), ("RA 79", "RA 80"),
        ("RA 81", "RA 82"), ("RA 83", "RA 84"), ("RA 85", "RA 86"), ("RA 87", "RA 88"),
        ("RA 89", "RA 90"), ("RA 91", "RA 92"), ("RA 93", "RA 94"), ("RA 95", "RA 96"),
        ("RA 97", "RA 98"), ("RA 99", "RA 100"), ("RA 101", "RA 102"), ("RA 103", "RA 104"),
        ("RA 105", "RA 106"), ("RA 107", "RA 108"), ("RA 109", "RA 110"), ("RA 111", "RA 112"),
        ("RA 113", "RA 114"), ("RA 115", "RA 116"), ("RA 117", "RA 118"), ("RA 119", "RA 120"),
        ("RA 121", "RA 122"), ("RA 123", "RA 124"), ("RA 125", "RA 126"), ("RA 127", "RA 128"),
        ("PH L", "PH R"),
    ],
    playback: [
        ("RA 1", "RA 2"), ("RA 3", "RA 4"), ("RA 5", "RA 6"), ("RA 7", "RA 8"),
        ("RA 9", "RA 10"), ("RA 11", "RA 12"), ("RA 13", "RA 14"), ("RA 15", "RA 16"),
        ("RA 17", "RA 18"), ("RA 19", "RA 20"), ("RA 21", "RA 22"), ("RA 23", "RA 24"),
        ("RA 25", "RA 26"), ("RA 27", "RA 28"), ("RA 29", "RA 30"), ("RA 31", "RA 32"),
        ("RA 33", "RA 34"), ("RA 35", "RA 36"), ("RA 37", "RA 38"), ("RA 39", "RA 40"),
        ("RA 41", "RA 42"), ("RA 43", "RA 44"), ("RA 45", "RA 46"), ("RA 47", "RA 48"),
        ("RA 49", "RA 50"), ("RA 51", "RA 52"), ("RA 53", "RA 54"), ("RA 55", "RA 56"),
        ("RA 57", "RA 58"), ("RA 59", "RA 60"), ("RA 61", "RA 62"), ("RA 63", "RA 64"),
        ("RA 65", "RA 66"), ("RA 67", "RA 68"), ("RA 69", "RA 70"), ("RA 71", "RA 72"),
        ("RA 73", "RA 74"), ("RA 75", "RA 76"), ("RA 77", "RA 78"), ("RA 79", "RA 80"),
        ("RA 81", "RA 82"), ("RA 83", "RA 84"), ("RA 85", "RA 86"), ("RA 87", "RA 88"),
        ("RA 89", "RA 90"), ("RA 91", "RA 92"), ("RA 93", "RA 94"), ("RA 95", "RA 96"),
        ("RA 97", "RA 98"), ("RA 99", "RA 100"), ("RA 101", "RA 102"), ("RA 103", "RA 104"),
        ("RA 105", "RA 106"), ("RA 107", "RA 108"), ("RA 109", "RA 110"), ("RA 111", "RA 112"),
        ("RA 113", "RA 114"), ("RA 115", "RA 116"), ("RA 117", "RA 118"), ("RA 119", "RA 120"),
        ("RA 121", "RA 122"), ("RA 123", "RA 124"), ("RA 125", "RA 126"), ("RA 127", "RA 128"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64],
};
const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 128,
    min_outputs: 130,
    min_playback: 128,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::DigifaceRavenna,
    model_name: "Digiface Ravenna",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal"],
    preamps: &[],
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: None,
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
        assert_eq!(CHANNELS.output_pair_count(), 65);
        assert_eq!(CHANNELS.playback_pairs.len(), 64);
    }
}
