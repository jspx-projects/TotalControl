//! Digiface AES device profile (TotalMix FX product 0x26).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (14 inputs / 16 playback / 16 outputs at 1x). The settings class
//! is USBH19 with a dedicated input head of 9 (including field
//! 0x14) and the shared output head, DSP loop and settings tail;
//! no output-DSP block and no field-15 entry. Channel names are
//! the TotalMix FX factory display names. The two Mic inputs carry
//! preamp rows (max 75, step 1). Operations are the UCX sibling
//! set, provisional. Record arm is false. No kernel driver or
//! hardware backend exists yet; this profile is reachable through
//! the mock simulation only.

use crate::profile::{
    ChannelTable, DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, PreampSpec, ProfileId,
    ReadPolicy, Requirements, RoutingMode,
};
use super::ufx::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};
pub const CHANNELS: ChannelTable = crate::channel_table! {
    inputs: [
        ("AES L", SPDIF), ("AES R", SPDIF), ("SPDIF L", SPDIF), ("SPDIF R", SPDIF),
        ("Mic 1", Mic), ("Mic 2", Mic), ("ADAT 1", ADAT), ("ADAT 2", ADAT),
        ("ADAT 3", ADAT), ("ADAT 4", ADAT), ("ADAT 5", ADAT), ("ADAT 6", ADAT),
        ("ADAT 7", ADAT), ("ADAT 8", ADAT),
    ],
    outputs: [
        ("AES L", "AES R"), ("SPDIF L", "SPDIF R"), ("AN 1", "AN 2"), ("Phones L", "Phones R"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
    ],
    playback: [
        ("AES L", "AES R"), ("SPDIF L", "SPDIF R"), ("AN 1", "AN 2"), ("Phones L", "Phones R"),
        ("ADAT 1", "ADAT 2"), ("ADAT 3", "ADAT 4"), ("ADAT 5", "ADAT 6"), ("ADAT 7", "ADAT 8"),
    ],
    order: &[0, 1, 2, 3, 4, 5, 6, 7],
};
const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 4,
        gain_min: 0.0,
        gain_max: 75.0,
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 5,
        gain_min: 0.0,
        gain_max: 75.0,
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
    layout: MeterLayout::None,
    hardware: false,
    playback: false,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 14,
    min_outputs: 16,
    min_playback: 16,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::DigifaceAes,
    model_name: "Digiface AES",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: None,
    requires: REQUIRES,
    block5: crate::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: true,
    dsp: true,
    record_arm: false,
    balance_derived: false,
    line_in_ref_split: true,
    ref_level_without_input_level: false,
    equal_power_pan_only: false,
    output_strip_level_is_ref_code: false,
    midi_ports: 0,
    phones_paths: 0,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

#[cfg(test)]
mod tests {
    use super::CHANNELS;

    #[test]
    fn topology_counts() {
        assert_eq!(CHANNELS.input_count(), 14);
        assert_eq!(CHANNELS.output_pair_count(), 8);
        assert_eq!(CHANNELS.playback_pairs.len(), 8);
    }
}
