//! Fireface 802 device profile (TotalMix FX product 0x0a).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (30/30/30 at 1x, the same count row as the UFX). The settings class
//! is CUCXUFX, shared with the UFX and UCX. Channel structure and
//! names are the UFX tables; this profile reuses the UFX channel
//! table directly. Preamp rows follow the 802 capability-mask law:
//! inputs 0..7 carry gain max 12 step 0.5 with no phantom, pad,
//! instrument or autoset bit; inputs 8..11 carry the default gain
//! 65/1 with phantom and instrument bits. Pad and autoset bits are
//! absent from every 802 input mask, so the input operation set is
//! the UFX sibling set without those two operations.
//! Record arm is false: the 802 patcher branch never writes the
//! field-15 registers. No kernel driver or hardware backend exists
//! yet; this profile is reachable through the mock simulation only.

use crate::profile::{
    DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, Operation, OperationSet, PreampSpec,
    ProfileId, ReadPolicy, Requirements, RoutingMode,
};

use super::ufx::{GLOBALS, OUTPUT_OPS, PLAYBACK_OPS};

/// The UFX input operation set without Pad and Autoset.
const INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Phase,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Eq,
        Operation::LowCut,
        Operation::Dynamics,
        Operation::FxSend,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Instrument,
        Operation::Level,
    ],
    &[Operation::Gain],
);

pub use super::ufx::CHANNELS;

const PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(12.0),
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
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
        autoset: false,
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
        autoset: false,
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
        autoset: false,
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
        autoset: false,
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
        autoset: false,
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
        autoset: false,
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
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 8,
        gain_min: 0.0,
        gain_max: crate::profile::GainMax::Fixed(65.0),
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
        gain_max: crate::profile::GainMax::Fixed(65.0),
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
        gain_max: crate::profile::GainMax::Fixed(65.0),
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
        gain_max: crate::profile::GainMax::Fixed(65.0),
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
    layout: MeterLayout::UfxVerbatim,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 30,
    min_outputs: 30,
    min_playback: 30,
    meter_len: Some(392),
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::Fireface802,
    model_name: "Fireface 802",
    connection: crate::profile::HostConnection::Usb,
    channels: &CHANNELS,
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
