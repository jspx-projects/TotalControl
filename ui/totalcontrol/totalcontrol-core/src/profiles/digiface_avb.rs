//! Digiface AVB device profile (TotalMix FX product 0x1e).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! fallback law (128 inputs / 128 playback / 130 outputs at 1x;
//! the two extra outputs are the phones pair). The settings class
//! is CDF. Channel names are the plain factory numbers (the name
//! function's default branch), with the phones pair named PH L/R.
//! No channel carries a preamp. Operations are the Digiface USB
//! sibling set, provisional. The kernel binds the USB 2.0
//! personality (USB product `0x3ff2`) on the pitch transport with
//! verbatim queued words; this profile is also reachable through
//! the mock simulation. The profile meter length stays unset.


use crate::profile::{ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, ProfileId,
    Requirements, RoutingMode};
use super::digiface_usb::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("1", Network), ("2", Network), ("3", Network), ("4", Network),
        ("5", Network), ("6", Network), ("7", Network), ("8", Network),
        ("9", Network), ("10", Network), ("11", Network), ("12", Network),
        ("13", Network), ("14", Network), ("15", Network), ("16", Network),
        ("17", Network), ("18", Network), ("19", Network), ("20", Network),
        ("21", Network), ("22", Network), ("23", Network), ("24", Network),
        ("25", Network), ("26", Network), ("27", Network), ("28", Network),
        ("29", Network), ("30", Network), ("31", Network), ("32", Network),
        ("33", Network), ("34", Network), ("35", Network), ("36", Network),
        ("37", Network), ("38", Network), ("39", Network), ("40", Network),
        ("41", Network), ("42", Network), ("43", Network), ("44", Network),
        ("45", Network), ("46", Network), ("47", Network), ("48", Network),
        ("49", Network), ("50", Network), ("51", Network), ("52", Network),
        ("53", Network), ("54", Network), ("55", Network), ("56", Network),
        ("57", Network), ("58", Network), ("59", Network), ("60", Network),
        ("61", Network), ("62", Network), ("63", Network), ("64", Network),
        ("65", Network), ("66", Network), ("67", Network), ("68", Network),
        ("69", Network), ("70", Network), ("71", Network), ("72", Network),
        ("73", Network), ("74", Network), ("75", Network), ("76", Network),
        ("77", Network), ("78", Network), ("79", Network), ("80", Network),
        ("81", Network), ("82", Network), ("83", Network), ("84", Network),
        ("85", Network), ("86", Network), ("87", Network), ("88", Network),
        ("89", Network), ("90", Network), ("91", Network), ("92", Network),
        ("93", Network), ("94", Network), ("95", Network), ("96", Network),
        ("97", Network), ("98", Network), ("99", Network), ("100", Network),
        ("101", Network), ("102", Network), ("103", Network), ("104", Network),
        ("105", Network), ("106", Network), ("107", Network), ("108", Network),
        ("109", Network), ("110", Network), ("111", Network), ("112", Network),
        ("113", Network), ("114", Network), ("115", Network), ("116", Network),
        ("117", Network), ("118", Network), ("119", Network), ("120", Network),
        ("121", Network), ("122", Network), ("123", Network), ("124", Network),
        ("125", Network), ("126", Network), ("127", Network), ("128", Network),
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
        ("65", "66"), ("67", "68"), ("69", "70"), ("71", "72"),
        ("73", "74"), ("75", "76"), ("77", "78"), ("79", "80"),
        ("81", "82"), ("83", "84"), ("85", "86"), ("87", "88"),
        ("89", "90"), ("91", "92"), ("93", "94"), ("95", "96"),
        ("97", "98"), ("99", "100"), ("101", "102"), ("103", "104"),
        ("105", "106"), ("107", "108"), ("109", "110"), ("111", "112"),
        ("113", "114"), ("115", "116"), ("117", "118"), ("119", "120"),
        ("121", "122"), ("123", "124"), ("125", "126"), ("127", "128"),
        ("PH L", "PH R"),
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
        ("65", "66"), ("67", "68"), ("69", "70"), ("71", "72"),
        ("73", "74"), ("75", "76"), ("77", "78"), ("79", "80"),
        ("81", "82"), ("83", "84"), ("85", "86"), ("87", "88"),
        ("89", "90"), ("91", "92"), ("93", "94"), ("95", "96"),
        ("97", "98"), ("99", "100"), ("101", "102"), ("103", "104"),
        ("105", "106"), ("107", "108"), ("109", "110"), ("111", "112"),
        ("113", "114"), ("115", "116"), ("117", "118"), ("119", "120"),
        ("121", "122"), ("123", "124"), ("125", "126"), ("127", "128"),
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
    id: ProfileId::DigifaceAvb,
    model_name: "Digiface AVB",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &[
        "Internal Clock",
        "Word Clock",
        "Input Stream 1",
        "Input Stream 2",
        "Input Stream 3",
        "Input Stream 4",
        "Input Stream 5",
        "Input Stream 6",
        "Input Stream 7",
        "Input Stream 8",
        "Input Stream 9",
        "Input Stream 10",
        "Input Stream 11",
        "Input Stream 12",
        "Input Stream 13",
        "Input Stream 14",
    ],
    preamps: &[],
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([65, 65, 33]),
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
