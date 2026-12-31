//! Babyface Pro FX device profile (TotalMix FX product 0x2b).
//!
//! Topology counts are decoded from the TotalMix FX 2.1 binary
//! (12/12/12 at 1x, the same count row as the Babyface Pro). The
//! settings class is the USBH19 class, not the UC/Babyface-Pro class.
//! The serving connection class is `CCardIOUCX`. TMFX states no URB
//! packet size for this product, so `meter_len` stays `None`.
//! The channel table is taken over from the Babyface Pro (the name
//! function places both products in the same case).
//! Operations are the UCX sibling set (this model has a
//! DSP effects section), provisional until the per-product
//! capability-mask bits are differential-decoded. The kernel binds
//! this unit on the interrupt transport (interface 5); hardware
//! stream-open confirmation is pending.

use crate::profile::{
    DeviceProfile, LayoutSpec, MeterLayout, MeterSpec, Operation, OperationSet, ProfileId,
    Requirements, RoutingMode,
};

use super::babyface_pro::PREAMPS as PRO_PREAMPS;
use super::ufx::{GLOBALS, OUTPUT_OPS, PLAYBACK_OPS};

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
        Operation::Pad,
        Operation::Instrument,
        Operation::Autoset,
    ],
    &[Operation::Gain],
);

const METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UcxIiRing,
    hardware: true,
    playback: true,
};

const LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const REQUIRES: Requirements = Requirements {
    min_inputs: 12,
    min_outputs: 12,
    min_playback: 12,
    meter_len: None,
};

pub const PROFILE: DeviceProfile = DeviceProfile {
    id: ProfileId::BabyfaceProFx,
    model_name: "Babyface Pro FX",
    connection: crate::profile::HostConnection::Usb,
    channels: &super::babyface_pro::CHANNELS,
    routing: RoutingMode::Cell,
    input_ops: INPUT_OPS,
    playback_ops: PLAYBACK_OPS,
    output_ops: OUTPUT_OPS,
    globals: GLOBALS,
    clock_sources: &["Internal", "Optical In"],
    preamps: PRO_PREAMPS,
    meters: METERS,
    layout: LAYOUT,
    device_layout: None,
    main_display_pairs: Some([6, 4, 3]),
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

#[cfg(test)]
mod tests {
    use super::PROFILE;

    #[test]
    fn shares_the_babyface_pro_topology_counts() {
        assert_eq!(PROFILE.input_count(), 12);
        assert_eq!(PROFILE.output_pair_count(), 6);
    }
}
