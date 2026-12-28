//! Fireface UFX II device profile (TotalMix FX product 0x1f).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (30/30/30 at 1x, the same count row as the UFX). The settings class
//! differs from the UFX: this product uses the packed-flush class
//! shared with the UFX+ and UFX III, not the UCX class. Channel
//! structure and names are taken over from the UFX port layout (the
//! name function places both products in the same case).
//! Operations are the UCX sibling set, provisional until
//! the per-product capability-mask bits are differential-decoded.
//! The kernel driver binds this product on the MADI pitch
//! transport (audio, meters and the EP `0x0b`/`0x8a` word pair);
//! hardware stream-open confirmation is pending.

use crate::profile::{
    DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, PreampSpec, ProfileId, ReadPolicy,
    Requirements, RoutingMode,
};

use super::ufx::{GLOBALS, INPUT_OPS, OUTPUT_OPS, PLAYBACK_OPS};

/// Preamp rows as the UFX, with gain ranges from the TMFX range law
/// `FUN_14005dc90` (case 0x1c/0x1f/0x28: ch 0-7 max 12 step 0.5;
/// ch 8-11 max 75 step 1). Switch flags stay provisional with the ops.
pub(crate) const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 4,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 5,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 6,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 7,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },

    PreampSpec {
        input: 8,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 9,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 10,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 11,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(75.0),
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::Unified,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 30,
    min_outputs: 30,
    min_playback: 30,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::UfxIi,
    model_name: "Fireface UFX II",
    connection: crate::profile::HostConnection::Usb,
    channels: &super::ufx::CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "AES", "ADAT 1", "ADAT 2", "Word Clock"],
    preamps: PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([15, 11, 9]),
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

#[cfg(test)]
mod tests {
    use super::PROFILE;

    #[test]
    fn shares_the_ufx_topology_counts() {
        assert_eq!(PROFILE.input_count(), 30);
        assert_eq!(PROFILE.output_pair_count(), 15);
    }
}
