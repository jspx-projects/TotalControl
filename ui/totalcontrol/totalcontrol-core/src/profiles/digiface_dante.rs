//! Digiface Dante device profile (TotalMix FX product 0x21).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (128 inputs / 128 playback / 130 outputs at 1x; the two extra
//! outputs are the phones pair). The settings class is CDF. Channel
//! names are generated (DA 1..DA 64 and MA 1..MA 64). No channel
//! carries a preamp. Operations are the Digiface USB sibling set,
//! provisional. Record arm is not established for this class and is
//! carried as false. The kernel binds the USB 2.0 personality
//! (USB product `0x3fa1`) at alternate 1 and the USB 3.0
//! personality (`0x3fa2`) at alternate 2 on the pitch transport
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
        ("DA 1", Network), ("DA 2", Network), ("DA 3", Network), ("DA 4", Network),
        ("DA 5", Network), ("DA 6", Network), ("DA 7", Network), ("DA 8", Network),
        ("DA 9", Network), ("DA 10", Network), ("DA 11", Network), ("DA 12", Network),
        ("DA 13", Network), ("DA 14", Network), ("DA 15", Network), ("DA 16", Network),
        ("DA 17", Network), ("DA 18", Network), ("DA 19", Network), ("DA 20", Network),
        ("DA 21", Network), ("DA 22", Network), ("DA 23", Network), ("DA 24", Network),
        ("DA 25", Network), ("DA 26", Network), ("DA 27", Network), ("DA 28", Network),
        ("DA 29", Network), ("DA 30", Network), ("DA 31", Network), ("DA 32", Network),
        ("DA 33", Network), ("DA 34", Network), ("DA 35", Network), ("DA 36", Network),
        ("DA 37", Network), ("DA 38", Network), ("DA 39", Network), ("DA 40", Network),
        ("DA 41", Network), ("DA 42", Network), ("DA 43", Network), ("DA 44", Network),
        ("DA 45", Network), ("DA 46", Network), ("DA 47", Network), ("DA 48", Network),
        ("DA 49", Network), ("DA 50", Network), ("DA 51", Network), ("DA 52", Network),
        ("DA 53", Network), ("DA 54", Network), ("DA 55", Network), ("DA 56", Network),
        ("DA 57", Network), ("DA 58", Network), ("DA 59", Network), ("DA 60", Network),
        ("DA 61", Network), ("DA 62", Network), ("DA 63", Network), ("DA 64", Network),
        ("MA 1", Network), ("MA 2", Network), ("MA 3", Network), ("MA 4", Network),
        ("MA 5", Network), ("MA 6", Network), ("MA 7", Network), ("MA 8", Network),
        ("MA 9", Network), ("MA 10", Network), ("MA 11", Network), ("MA 12", Network),
        ("MA 13", Network), ("MA 14", Network), ("MA 15", Network), ("MA 16", Network),
        ("MA 17", Network), ("MA 18", Network), ("MA 19", Network), ("MA 20", Network),
        ("MA 21", Network), ("MA 22", Network), ("MA 23", Network), ("MA 24", Network),
        ("MA 25", Network), ("MA 26", Network), ("MA 27", Network), ("MA 28", Network),
        ("MA 29", Network), ("MA 30", Network), ("MA 31", Network), ("MA 32", Network),
        ("MA 33", Network), ("MA 34", Network), ("MA 35", Network), ("MA 36", Network),
        ("MA 37", Network), ("MA 38", Network), ("MA 39", Network), ("MA 40", Network),
        ("MA 41", Network), ("MA 42", Network), ("MA 43", Network), ("MA 44", Network),
        ("MA 45", Network), ("MA 46", Network), ("MA 47", Network), ("MA 48", Network),
        ("MA 49", Network), ("MA 50", Network), ("MA 51", Network), ("MA 52", Network),
        ("MA 53", Network), ("MA 54", Network), ("MA 55", Network), ("MA 56", Network),
        ("MA 57", Network), ("MA 58", Network), ("MA 59", Network), ("MA 60", Network),
        ("MA 61", Network), ("MA 62", Network), ("MA 63", Network), ("MA 64", Network),
    ],
    outputs: [
        ("DA 1", "DA 2"), ("DA 3", "DA 4"), ("DA 5", "DA 6"), ("DA 7", "DA 8"),
        ("DA 9", "DA 10"), ("DA 11", "DA 12"), ("DA 13", "DA 14"), ("DA 15", "DA 16"),
        ("DA 17", "DA 18"), ("DA 19", "DA 20"), ("DA 21", "DA 22"), ("DA 23", "DA 24"),
        ("DA 25", "DA 26"), ("DA 27", "DA 28"), ("DA 29", "DA 30"), ("DA 31", "DA 32"),
        ("DA 33", "DA 34"), ("DA 35", "DA 36"), ("DA 37", "DA 38"), ("DA 39", "DA 40"),
        ("DA 41", "DA 42"), ("DA 43", "DA 44"), ("DA 45", "DA 46"), ("DA 47", "DA 48"),
        ("DA 49", "DA 50"), ("DA 51", "DA 52"), ("DA 53", "DA 54"), ("DA 55", "DA 56"),
        ("DA 57", "DA 58"), ("DA 59", "DA 60"), ("DA 61", "DA 62"), ("DA 63", "DA 64"),
        ("MA 1", "MA 2"), ("MA 3", "MA 4"), ("MA 5", "MA 6"), ("MA 7", "MA 8"),
        ("MA 9", "MA 10"), ("MA 11", "MA 12"), ("MA 13", "MA 14"), ("MA 15", "MA 16"),
        ("MA 17", "MA 18"), ("MA 19", "MA 20"), ("MA 21", "MA 22"), ("MA 23", "MA 24"),
        ("MA 25", "MA 26"), ("MA 27", "MA 28"), ("MA 29", "MA 30"), ("MA 31", "MA 32"),
        ("MA 33", "MA 34"), ("MA 35", "MA 36"), ("MA 37", "MA 38"), ("MA 39", "MA 40"),
        ("MA 41", "MA 42"), ("MA 43", "MA 44"), ("MA 45", "MA 46"), ("MA 47", "MA 48"),
        ("MA 49", "MA 50"), ("MA 51", "MA 52"), ("MA 53", "MA 54"), ("MA 55", "MA 56"),
        ("MA 57", "MA 58"), ("MA 59", "MA 60"), ("MA 61", "MA 62"), ("MA 63", "MA 64"),
        ("PH L", "PH R"),
    ],
    playback: [
        ("DA 1", "DA 2"), ("DA 3", "DA 4"), ("DA 5", "DA 6"), ("DA 7", "DA 8"),
        ("DA 9", "DA 10"), ("DA 11", "DA 12"), ("DA 13", "DA 14"), ("DA 15", "DA 16"),
        ("DA 17", "DA 18"), ("DA 19", "DA 20"), ("DA 21", "DA 22"), ("DA 23", "DA 24"),
        ("DA 25", "DA 26"), ("DA 27", "DA 28"), ("DA 29", "DA 30"), ("DA 31", "DA 32"),
        ("DA 33", "DA 34"), ("DA 35", "DA 36"), ("DA 37", "DA 38"), ("DA 39", "DA 40"),
        ("DA 41", "DA 42"), ("DA 43", "DA 44"), ("DA 45", "DA 46"), ("DA 47", "DA 48"),
        ("DA 49", "DA 50"), ("DA 51", "DA 52"), ("DA 53", "DA 54"), ("DA 55", "DA 56"),
        ("DA 57", "DA 58"), ("DA 59", "DA 60"), ("DA 61", "DA 62"), ("DA 63", "DA 64"),
        ("MA 1", "MA 2"), ("MA 3", "MA 4"), ("MA 5", "MA 6"), ("MA 7", "MA 8"),
        ("MA 9", "MA 10"), ("MA 11", "MA 12"), ("MA 13", "MA 14"), ("MA 15", "MA 16"),
        ("MA 17", "MA 18"), ("MA 19", "MA 20"), ("MA 21", "MA 22"), ("MA 23", "MA 24"),
        ("MA 25", "MA 26"), ("MA 27", "MA 28"), ("MA 29", "MA 30"), ("MA 31", "MA 32"),
        ("MA 33", "MA 34"), ("MA 35", "MA 36"), ("MA 37", "MA 38"), ("MA 39", "MA 40"),
        ("MA 41", "MA 42"), ("MA 43", "MA 44"), ("MA 45", "MA 46"), ("MA 47", "MA 48"),
        ("MA 49", "MA 50"), ("MA 51", "MA 52"), ("MA 53", "MA 54"), ("MA 55", "MA 56"),
        ("MA 57", "MA 58"), ("MA 59", "MA 60"), ("MA 61", "MA 62"), ("MA 63", "MA 64"),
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
    id: ProfileId::DigifaceDante,
    model_name: "Digiface Dante",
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
