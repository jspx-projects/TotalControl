//! USB.MADI device profile (TotalMix FX product 0x2c).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! fallback law (64 inputs / 64 playback / 64 outputs at 1x,
//! halving per rate band). The settings class is CHM, shared with
//! the MADIface USB, the Digiface USB and the MADIface XT.
//! Channel names are the plain factory numbers (the name
//! function's default branch). No channel carries a preamp.
//! Operations are the Digiface USB sibling set, provisional. The
//! kernel driver binds this product; the packed backend serves it
//! on the queued cell law. The mock simulation remains available.


use crate::profile::{ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, ProfileId,
    Requirements, RoutingMode};
use super::digiface_usb::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("1", Madi), ("2", Madi), ("3", Madi), ("4", Madi),
        ("5", Madi), ("6", Madi), ("7", Madi), ("8", Madi),
        ("9", Madi), ("10", Madi), ("11", Madi), ("12", Madi),
        ("13", Madi), ("14", Madi), ("15", Madi), ("16", Madi),
        ("17", Madi), ("18", Madi), ("19", Madi), ("20", Madi),
        ("21", Madi), ("22", Madi), ("23", Madi), ("24", Madi),
        ("25", Madi), ("26", Madi), ("27", Madi), ("28", Madi),
        ("29", Madi), ("30", Madi), ("31", Madi), ("32", Madi),
        ("33", Madi), ("34", Madi), ("35", Madi), ("36", Madi),
        ("37", Madi), ("38", Madi), ("39", Madi), ("40", Madi),
        ("41", Madi), ("42", Madi), ("43", Madi), ("44", Madi),
        ("45", Madi), ("46", Madi), ("47", Madi), ("48", Madi),
        ("49", Madi), ("50", Madi), ("51", Madi), ("52", Madi),
        ("53", Madi), ("54", Madi), ("55", Madi), ("56", Madi),
        ("57", Madi), ("58", Madi), ("59", Madi), ("60", Madi),
        ("61", Madi), ("62", Madi), ("63", Madi), ("64", Madi),
    ],
    outputs: [
        ("1", "2"), ("3", "4"), ("5", "6"), ("7", "8"),
        ("9", "10"), ("11", "12"), ("13", "14"), ("15", "16"),
        ("17", "18"), ("19", "20"), ("21", "22"), ("23", "24"),
        ("25", "26"), ("27", "28"), ("29", "30"), ("31", "32"),
        ("33", "34"), ("35", "36"), ("37", "38"), ("39", "40"),
        ("41", "42"), ("43", "44"), ("45", "46"), ("47", "48"),
        ("49", "50"), ("51", "52"), ("53", "54"), ("55", "56"),
        ("57", "58"), ("59", "60"), ("61", "62"), ("63", "64"),
    ],
    playback: [
        ("1", "2"), ("3", "4"), ("5", "6"), ("7", "8"),
        ("9", "10"), ("11", "12"), ("13", "14"), ("15", "16"),
        ("17", "18"), ("19", "20"), ("21", "22"), ("23", "24"),
        ("25", "26"), ("27", "28"), ("29", "30"), ("31", "32"),
        ("33", "34"), ("35", "36"), ("37", "38"), ("39", "40"),
        ("41", "42"), ("43", "44"), ("45", "46"), ("47", "48"),
        ("49", "50"), ("51", "52"), ("53", "54"), ("55", "56"),
        ("57", "58"), ("59", "60"), ("61", "62"), ("63", "64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31],
};

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 64,
    min_outputs: 64,
    min_playback: 64,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::UsbMadi,
    model_name: "USB.MADI",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["USB Interface", "Device"],
    preamps: &[],
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([32, 16, 8]),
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
        assert_eq!(CHANNELS.input_count(), 64);
        assert_eq!(CHANNELS.output_pair_count(), 32);
        assert_eq!(CHANNELS.playback_pairs.len(), 32);
    }
}
