//! Fireface UFX+ device profile (TotalMix FX product 0x1c).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (94/94/94 at 1x, the same count row as the UFX III) on the
//! USB 3.0 personality (USB product `0x3fc1`). The USB 2.0
//! personality (USB product `0x3fc2`) carries its own profile
//! below (30/30/30 at 1x): the two personalities share the mixer
//! product and settings class, and selection is by USB product
//! id. The settings
//! class is CUFXP, shared with the UFX II and UFX III. Channel
//! structure and names are the UFX III tables (the name function
//! places both products in the same case, fixed 30-channel tables
//! then generated MADI names); this profile reuses the UFX III
//! channel table directly. Preamp rows and ranges are the UFX II
//! rows (same gain-law case). Record arm is true. Operations are
//! the UFX sibling set, provisional. No kernel driver binds the
//! USB 3.0 personality yet; this profile is reachable through the
//! mock simulation only. The USB 2.0 personality below is
//! kernel-bound on the MADI pitch transport (audio, meters and
//! the EP `0x0b`/`0x8a` word pair); hardware stream-open
//! confirmation is pending.

use crate::profile::{DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, ProfileId, Requirements, RoutingMode};

use super::ufx::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};
use super::ufx_ii::PREAMPS;
use super::ufx_iii::CHANNELS;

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
    id: ProfileId::UfxPlus,
    model_name: "Fireface UFX+",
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
    midi_ports: 1,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};

const REQUIRES_USB2: Requirements = Requirements {
    min_inputs: 30,
    min_outputs: 30,
    min_playback: 30,
    meter_len: None,
};

/// USB 2.0 personality (USB product `0x3fc2`, driver model `0xc`):
/// the fixed 30-channel table, wire counts 30/22/18 at 1x/2x/4x.
pub const PROFILE_USB2: DeviceProfile = DeviceProfile {
    id: ProfileId::UfxPlusUsb2,
    model_name: "Fireface UFX+ (USB2)",
    connection: crate::profile::HostConnection::Usb,
    channels: &super::ufx::CHANNELS,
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
    midi_ports: 1,
    phones_paths: 4,
    dsp_weights: crate::profile::DspWeights::ZERO,
};
