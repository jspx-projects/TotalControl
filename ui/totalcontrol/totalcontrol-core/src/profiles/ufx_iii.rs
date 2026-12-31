//! Fireface UFX III device profile (TotalMix FX product 0x28).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (94/94/94 at 1x, falling 62 at 2x and 46 at 4x) on the USB 3.0
//! personality (USB product `0x3f83`). The USB 2.0 personality
//! (USB product `0x3f84`) carries its own profile below
//! (30/30/30 at 1x): the two personalities share the mixer
//! product and settings class, and selection is by USB product
//! id. The settings class
//! is the packed-flush CUFXP class, shared with the UFX+ and UFX II.
//! Channel structure by port: 12 analog inputs, AES pair, two ADAT
//! ports of 8, and a 64-channel MADI bus. Outputs mirror this with
//! two phones pairs in place of Mic 9-12. Channel names are the
//! TotalMix FX factory display names: the mono name function places
//! this product in the same case as the UFX+ (fixed 30-channel tables
//! for inputs and outputs, then generated MADI names).
//! Operations and clocks are the UFX II sibling set, provisional
//! until the per-product capability-mask
//! bits are differential-decoded. No kernel driver binds the
//! USB 3.0 personality yet; this profile is reachable through the
//! mock simulation only. The USB 2.0 personality below is
//! kernel-bound.

use crate::profile::{
    ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, ProfileId,
    Requirements, RoutingMode,
};

use super::ufx::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};
use super::ufx_ii::PREAMPS;

pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AN 1", Mic), ("AN 2", Mic), ("AN 3", Mic), ("AN 4", Mic),
        ("AN 5", Line), ("AN 6", Line), ("AN 7", Line), ("AN 8", Line),
        ("Mic 9", Mic), ("Mic 10", Mic), ("Mic 11", Mic), ("Mic 12", Mic),
        ("AES L", SPDIF), ("AES R", SPDIF), ("ADAT 1", ADAT), ("ADAT 2", ADAT),
        ("ADAT 3", ADAT), ("ADAT 4", ADAT), ("ADAT 5", ADAT), ("ADAT 6", ADAT),
        ("ADAT 7", ADAT), ("ADAT 8", ADAT), ("ADAT 9", ADAT), ("ADAT 10", ADAT),
        ("ADAT 11", ADAT), ("ADAT 12", ADAT), ("ADAT 13", ADAT), ("ADAT 14", ADAT),
        ("ADAT 15", ADAT), ("ADAT 16", ADAT), ("MADI 1", Madi), ("MADI 2", Madi),
        ("MADI 3", Madi), ("MADI 4", Madi), ("MADI 5", Madi), ("MADI 6", Madi),
        ("MADI 7", Madi), ("MADI 8", Madi), ("MADI 9", Madi), ("MADI 10", Madi),
        ("MADI 11", Madi), ("MADI 12", Madi), ("MADI 13", Madi), ("MADI 14", Madi),
        ("MADI 15", Madi), ("MADI 16", Madi), ("MADI 17", Madi), ("MADI 18", Madi),
        ("MADI 19", Madi), ("MADI 20", Madi), ("MADI 21", Madi), ("MADI 22", Madi),
        ("MADI 23", Madi), ("MADI 24", Madi), ("MADI 25", Madi), ("MADI 26", Madi),
        ("MADI 27", Madi), ("MADI 28", Madi), ("MADI 29", Madi), ("MADI 30", Madi),
        ("MADI 31", Madi), ("MADI 32", Madi), ("MADI 33", Madi), ("MADI 34", Madi),
        ("MADI 35", Madi), ("MADI 36", Madi), ("MADI 37", Madi), ("MADI 38", Madi),
        ("MADI 39", Madi), ("MADI 40", Madi), ("MADI 41", Madi), ("MADI 42", Madi),
        ("MADI 43", Madi), ("MADI 44", Madi), ("MADI 45", Madi), ("MADI 46", Madi),
        ("MADI 47", Madi), ("MADI 48", Madi), ("MADI 49", Madi), ("MADI 50", Madi),
        ("MADI 51", Madi), ("MADI 52", Madi), ("MADI 53", Madi), ("MADI 54", Madi),
        ("MADI 55", Madi), ("MADI 56", Madi), ("MADI 57", Madi), ("MADI 58", Madi),
        ("MADI 59", Madi), ("MADI 60", Madi), ("MADI 61", Madi), ("MADI 62", Madi),
        ("MADI 63", Madi), ("MADI 64", Madi),
    ],
    outputs: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("PH 9", "PH 10"), ("PH 11", "PH 12"), ("AES L", "AES R"), ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"), ("ADAT 9", "ADAT 10"),
        ("ADAT 11", "ADAT 12"), ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"), ("MADI 1", "MADI 2"),
        ("MADI 3", "MADI 4"), ("MADI 5", "MADI 6"), ("MADI 7", "MADI 8"), ("MADI 9", "MADI 10"),
        ("MADI 11", "MADI 12"), ("MADI 13", "MADI 14"), ("MADI 15", "MADI 16"), ("MADI 17", "MADI 18"),
        ("MADI 19", "MADI 20"), ("MADI 21", "MADI 22"), ("MADI 23", "MADI 24"), ("MADI 25", "MADI 26"),
        ("MADI 27", "MADI 28"), ("MADI 29", "MADI 30"), ("MADI 31", "MADI 32"), ("MADI 33", "MADI 34"),
        ("MADI 35", "MADI 36"), ("MADI 37", "MADI 38"), ("MADI 39", "MADI 40"), ("MADI 41", "MADI 42"),
        ("MADI 43", "MADI 44"), ("MADI 45", "MADI 46"), ("MADI 47", "MADI 48"), ("MADI 49", "MADI 50"),
        ("MADI 51", "MADI 52"), ("MADI 53", "MADI 54"), ("MADI 55", "MADI 56"), ("MADI 57", "MADI 58"),
        ("MADI 59", "MADI 60"), ("MADI 61", "MADI 62"), ("MADI 63", "MADI 64"),
    ],
    playback: [
        ("AN 1", "AN 2"), ("AN 3", "AN 4"), ("AN 5", "AN 6"), ("AN 7", "AN 8"),
        ("PH 9", "PH 10"), ("PH 11", "PH 12"), ("AES L", "AES R"), ("ADAT 1", "ADAT 2"),
        ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"), ("ADAT 9", "ADAT 10"),
        ("ADAT 11", "ADAT 12"), ("ADAT 13", "ADAT 14"), ("ADAT 15", "ADAT 16"), ("MADI 1", "MADI 2"),
        ("MADI 3", "MADI 4"), ("MADI 5", "MADI 6"), ("MADI 7", "MADI 8"), ("MADI 9", "MADI 10"),
        ("MADI 11", "MADI 12"), ("MADI 13", "MADI 14"), ("MADI 15", "MADI 16"), ("MADI 17", "MADI 18"),
        ("MADI 19", "MADI 20"), ("MADI 21", "MADI 22"), ("MADI 23", "MADI 24"), ("MADI 25", "MADI 26"),
        ("MADI 27", "MADI 28"), ("MADI 29", "MADI 30"), ("MADI 31", "MADI 32"), ("MADI 33", "MADI 34"),
        ("MADI 35", "MADI 36"), ("MADI 37", "MADI 38"), ("MADI 39", "MADI 40"), ("MADI 41", "MADI 42"),
        ("MADI 43", "MADI 44"), ("MADI 45", "MADI 46"), ("MADI 47", "MADI 48"), ("MADI 49", "MADI 50"),
        ("MADI 51", "MADI 52"), ("MADI 53", "MADI 54"), ("MADI 55", "MADI 56"), ("MADI 57", "MADI 58"),
        ("MADI 59", "MADI 60"), ("MADI 61", "MADI 62"), ("MADI 63", "MADI 64"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46],
};

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 94,
    min_outputs: 94,
    min_playback: 94,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::UfxIii,
    model_name: "Fireface UFX III",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &[
        "Internal",
        "Word Clock",
        "AES In",
        "Optical 1",
        "Optical 2",
        "MADI Optical",
        "MADI Coaxial",
    ],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([47, 27, 17]),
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

/// USB 2.0 personality channel table: the fixed 30-channel table
/// (12 analog inputs, AES pair, two ADAT ports of 8), the first
/// 30 channels of the USB 3.0 table. The wire counts fall to
/// 22 at 2x and 18 at 4x.
pub const CHANNELS_USB2: ChannelTable = super::ufx::CHANNELS;

const REQUIRES_USB2: Requirements = Requirements {
    min_inputs: 30,
    min_outputs: 30,
    min_playback: 30,
    meter_len: None,
};

pub const PROFILE_USB2: DeviceProfile = DeviceProfile {
    id: ProfileId::UfxIiiUsb2,
    model_name: "Fireface UFX III (USB2)",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS_USB2,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &[
        "Internal",
        "Word Clock",
        "AES In",
        "Optical 1",
        "Optical 2",
        "MADI Optical",
        "MADI Coaxial",
    ],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([15, 11, 9]),
    requires: REQUIRES_USB2,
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
    fn topology_is_ninetyfour_by_ninetyfour_by_ninetyfour() {
        assert_eq!(CHANNELS.input_count(), 94);
        assert_eq!(CHANNELS.output_pair_count(), 47);
        assert_eq!(CHANNELS.playback_pairs.len(), 47);
    }
}
