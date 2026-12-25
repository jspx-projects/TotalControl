//! Declarative device profiles — see
//! `docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md`.
//!
//! A [`ChannelTable`] describes the channel topology. A [`DeviceProfile`]
//! adds the host operations, globals, preamps, meters, layout selection and
//! connection requirements for one `(model, transport)` pair. The profile
//! table in [`crate::profiles`] is the single source for both.

use crate::capabilities::DeviceCapabilities;
use crate::channel::{ChannelType, InputChannel, OutputChannel, PlaybackChannel, Sensitivity};
use crate::ChannelId;

/// Read policy for one host operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadPolicy {
    /// The host reads the current value from the unit.
    Device,
    /// The host scene is authoritative; the unit has no readback.
    Host,
    /// The operation is not available.
    None,
}

/// Host operation on a channel row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Operation {
    Send,
    Routing,
    Pan,
    Mute,
    Solo,
    Phase,
    Trim,
    Name,
    Link,
    Eq,
    LowCut,
    Dynamics,
    FxSend,
    FxReturn,
    Loopback,
    Width,
    Ms,
    NoTrim,
    TalkbackReceive,
    Volume,
    Balance,
    Gain,
    Phantom,
    Pad,
    Instrument,
    Level,
    Autoset,
    Cue,
    RefLevel,
}

impl Operation {
    pub const ALL: [Operation; 27] = [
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
        Operation::FxReturn,
        Operation::Loopback,
        Operation::Width,
        Operation::Ms,
        Operation::NoTrim,
        Operation::TalkbackReceive,
        Operation::Volume,
        Operation::Balance,
        Operation::Gain,
        Operation::Phantom,
        Operation::Pad,
        Operation::Instrument,
        Operation::Level,
        Operation::Autoset,
    ];

    const fn bit(self) -> u64 {
        1u64 << self as u8
    }
}

/// The set operations for one channel class, plus the subset the host can
/// read from the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OperationSet {
    set: u64,
    device_read: u64,
}

impl OperationSet {
    pub const NONE: Self = Self {
        set: 0,
        device_read: 0,
    };

    pub const fn new(set: &[Operation], device_read: &[Operation]) -> Self {
        Self {
            set: bits(set),
            device_read: bits(device_read),
        }
    }

    pub const fn contains(self, operation: Operation) -> bool {
        self.set & operation.bit() != 0
    }

    pub fn read_policy(self, operation: Operation) -> ReadPolicy {
        if self.device_read & operation.bit() != 0 {
            ReadPolicy::Device
        } else if self.set & operation.bit() != 0 {
            ReadPolicy::Host
        } else {
            ReadPolicy::None
        }
    }
}

const fn bits(ops: &[Operation]) -> u64 {
    let mut value = 0;
    let mut i = 0;
    while i < ops.len() {
        value |= ops[i].bit();
        i += 1;
    }
    value
}

/// Host-operable device-wide control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GlobalControl {
    ClockSource,
    SampleRate,
    OpticalFormat,
    SpdifProfessional,
    WordClock,
    EqForRecord,
    Talkback,
    Dim,
    SpeakerB,
    Mono,
    Pitch,
    An12Link,
    /// Software word-clock input termination. Added last so the GlobalSet
    /// bit positions of the existing controls stay stable.
    WordClockTermination,
}

impl GlobalControl {
    const fn bit(self) -> u64 {
        1u64 << self as u8
    }
}

/// The set of host-operable device-wide controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GlobalSet {
    set: u64,
    device_read: u64,
}

impl GlobalSet {
    pub const NONE: Self = Self {
        set: 0,
        device_read: 0,
    };

    pub const fn new(set: &[GlobalControl], device_read: &[GlobalControl]) -> Self {
        Self {
            set: global_bits(set),
            device_read: global_bits(device_read),
        }
    }

    pub const fn contains(self, control: GlobalControl) -> bool {
        self.set & control.bit() != 0
    }

    pub fn read_policy(self, control: GlobalControl) -> ReadPolicy {
        if self.device_read & control.bit() != 0 {
            ReadPolicy::Device
        } else if self.set & control.bit() != 0 {
            ReadPolicy::Host
        } else {
            ReadPolicy::None
        }
    }
}

const fn global_bits(controls: &[GlobalControl]) -> u64 {
    let mut value = 0;
    let mut i = 0;
    while i < controls.len() {
        value |= controls[i].bit();
        i += 1;
    }
    value
}

/// How the profile addresses the mixer matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingMode {
    Pair,
    Cell,
}

/// One input's preamp data.
#[derive(Debug, Clone, Copy)]
pub struct PreampSpec {
    pub input: usize,
    pub gain_min: f32,
    pub gain_max: f32,
    pub gain_step: f32,
    pub phantom: bool,
    pub pad: bool,
    pub instrument: bool,
    pub level: bool,
    pub autoset: bool,
    /// Read policy for gain and the switches.
    pub read: ReadPolicy,
}

/// Host connection: the link between the unit and the computer.
/// Channel interconnects (MADI, AES, SPDIF, ADAT, Dante/network audio)
/// are per-channel types inside the unit, not the host connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostConnection {
    Usb,
    Pcie,
    Network,
}

/// Hardware meter capability.
#[derive(Debug, Clone, Copy)]
pub struct MeterSpec {
    pub layout: MeterLayout,
    pub hardware: bool,
    pub playback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterLayout {
    None,
    UcClass1,
    UcxIf1,
    BabyfaceClassic,
    BabyfaceProExpanded,
    UfxVerbatim,
    UcxIiRing,
}

/// Layout selection for a profile.
#[derive(Debug, Clone, Copy)]
pub struct LayoutSpec {
    pub template: &'static str,
}

/// Preconditions checked against `HwdepInfo`.
#[derive(Debug, Clone, Copy)]
pub struct Requirements {
    pub min_inputs: usize,
    pub min_outputs: usize,
    pub min_playback: usize,
    pub meter_len: Option<u32>,
}

/// Profile id, one per supported `(model, transport)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileId {
    UcPc,
    UcAp,
    UcxIf0,
    UcxIf5,
    BabyfaceClassic,
    BabyfacePro,
    BabyfaceProFx,
    Ufx,
    UfxIi,
    UfxIii,
    UfxPlus,
    Fireface802,
    UcxIi,
    UcIi,
    MadifacePro,
    MadifaceUsb,
    DigifaceUsb,
    DigifaceAes,
    DigifaceDante,
    DigifaceRavenna,
    MultifaceIii,
    MultifaceDante,
}

impl ProfileId {
    pub const ALL: [ProfileId; 22] = [
        ProfileId::UcPc,
        ProfileId::UcAp,
        ProfileId::UcxIf0,
        ProfileId::UcxIf5,
        ProfileId::BabyfaceClassic,
        ProfileId::BabyfacePro,
        ProfileId::BabyfaceProFx,
        ProfileId::Ufx,
        ProfileId::UfxIi,
        ProfileId::UfxIii,
        ProfileId::UfxPlus,
        ProfileId::Fireface802,
        ProfileId::UcxIi,
        ProfileId::UcIi,
        ProfileId::MadifacePro,
        ProfileId::MadifaceUsb,
        ProfileId::DigifaceUsb,
        ProfileId::DigifaceAes,
        ProfileId::DigifaceDante,
        ProfileId::DigifaceRavenna,
        ProfileId::MultifaceIii,
        ProfileId::MultifaceDante,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProfileId::UcPc => "uc_pc",
            ProfileId::UcAp => "uc_ap",
            ProfileId::UcxIf0 => "ucx_if0",
            ProfileId::UcxIf5 => "ucx_if5",
            ProfileId::BabyfaceClassic => "babyface_classic",
            ProfileId::BabyfacePro => "babyface_pro",
            ProfileId::BabyfaceProFx => "babyface_pro_fx",
            ProfileId::Ufx => "ufx",
            ProfileId::UfxIi => "ufx_ii",
            ProfileId::UfxIii => "ufx_iii",
            ProfileId::UfxPlus => "ufx_plus",
            ProfileId::Fireface802 => "fireface_802",
            ProfileId::UcxIi => "ucx_ii",
            ProfileId::UcIi => "uc_ii",
            ProfileId::MadifacePro => "madiface_pro",
            ProfileId::MadifaceUsb => "madiface_usb",
            ProfileId::DigifaceUsb => "digiface_usb",
            ProfileId::DigifaceAes => "digiface_aes",
            ProfileId::DigifaceDante => "digiface_dante",
            ProfileId::DigifaceRavenna => "digiface_ravenna",
            ProfileId::MultifaceIii => "multiface_iii",
            ProfileId::MultifaceDante => "multiface_dante",
        }
    }

    /// The reference host's product id for this profile.
    /// One profile per `(model, transport)`; the two UCX and UC
    /// personalities share their model's product id.
    pub fn tmfx_product(self) -> u32 {
        match self {
            ProfileId::UcPc | ProfileId::UcAp => 0x03,
            ProfileId::UcxIf0 | ProfileId::UcxIf5 => 0x06,
            ProfileId::BabyfaceClassic => 0x05,
            ProfileId::BabyfacePro => 0x1b,
            ProfileId::BabyfaceProFx => 0x2b,
            ProfileId::Ufx => 0x04,
            ProfileId::UfxIi => 0x1f,
            ProfileId::UfxIii => 0x28,
            ProfileId::UfxPlus => 0x1c,
            ProfileId::Fireface802 => 0x0a,
            ProfileId::UcxIi => 0x25,
            ProfileId::UcIi => 0x24,
            ProfileId::MadifacePro => 0x1d,
            ProfileId::MadifaceUsb => 0x09,
            ProfileId::DigifaceUsb => 0x20,
            ProfileId::DigifaceAes => 0x26,
            ProfileId::DigifaceDante => 0x21,
            ProfileId::DigifaceRavenna => 0x27,
            ProfileId::MultifaceIii => 0x22,
            ProfileId::MultifaceDante => 0x23,
        }
    }
}

/// Channel topology for one model.
#[derive(Debug, Clone, Copy)]
pub struct ChannelTable {
    /// One entry per physical hardware input, in channel-id order.
    pub inputs: &'static [InputSpec],
    /// One entry per physical stereo output pair, in device block order.
    pub outputs: &'static [OutputPairSpec],
    /// One entry per software-playback stereo pair, in device order.
    pub playback_pairs: &'static [OutputPairSpec],
    /// Hardware-output display order.
    pub output_order: &'static [usize],
}

impl ChannelTable {
    pub fn input_count(&self) -> usize {
        self.inputs.len()
    }

    pub fn output_pair_count(&self) -> usize {
        self.outputs.len()
    }

    pub fn build_inputs(&self) -> Vec<InputChannel> {
        self.inputs
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                let mut ch =
                    InputChannel::new(i, spec.name, spec.channel_type, self.output_pair_count());
                ch.sensitivity = if spec.channel_type == ChannelType::Instrument {
                    Some(Sensitivity::Plus4dBu)
                } else {
                    None
                };
                ch
            })
            .collect()
    }

    pub fn build_playbacks(&self) -> Vec<PlaybackChannel> {
        let mut pbs = Vec::new();
        let outputs = self.output_pair_count();
        for (i, pair) in self.playback_pairs.iter().enumerate() {
            let mut left = PlaybackChannel::new(i * 2, &format!("PCM {}", pair.left), outputs);
            let mut right =
                PlaybackChannel::new(i * 2 + 1, &format!("PCM {}", pair.right), outputs);
            let target = self.output_order.get(i).copied().unwrap_or(i);
            if let Some(slot) = left.volumes.get_mut(target) {
                *slot = 1.0;
            }
            if let Some(slot) = right.volumes.get_mut(target) {
                *slot = 1.0;
            }
            pbs.push(left);
            pbs.push(right);
        }
        pbs
    }

    pub fn build_outputs(&self) -> Vec<OutputChannel> {
        let mut outs = Vec::new();
        for (i, pair) in self.outputs.iter().enumerate() {
            outs.push(OutputChannel::new(i * 2, &format!("OUT {}", pair.left)));
            outs.push(OutputChannel::new(
                i * 2 + 1,
                &format!("OUT {}", pair.right),
            ));
        }
        outs
    }
}

#[derive(Debug, Clone, Copy)]
pub struct InputSpec {
    pub name: &'static str,
    pub channel_type: ChannelType,
}

#[derive(Debug, Clone, Copy)]
pub struct OutputPairSpec {
    pub left: &'static str,
    pub right: &'static str,
}

/// One `(model, transport)` profile.
/// Build a [`ChannelTable`] from one tabular literal.
///
/// A row is either a bracketed list or a parenthesised expression that
/// already yields the row's slice.  Names are the TotalMix FX factory names:
/// inputs in channel-id order, outputs in device block order, playback in
/// device order.
#[macro_export]
macro_rules! channel_table {
    (
        inputs: [ $( ($iname:literal, $itype:ident) ),* $(,)? ],
        outputs: [ $( ($oleft:literal, $oright:literal) ),* $(,)? ],
        playback: [ $( ($pleft:literal, $pright:literal) ),* $(,)? ],
        order: $order:expr $(,)?
    ) => {
        $crate::profile::ChannelTable {
            inputs: &[ $( $crate::profile::InputSpec {
                name: $iname,
                channel_type: $crate::channel::ChannelType::$itype,
            } ),* ],
            outputs: &[ $( $crate::profile::OutputPairSpec {
                left: $oleft, right: $oright,
            } ),* ],
            playback_pairs: &[ $( $crate::profile::OutputPairSpec {
                left: $pleft, right: $pright,
            } ),* ],
            output_order: $order,
        }
    };
    (
        inputs: ($inputs:expr),
        outputs: [ $( ($oleft:literal, $oright:literal) ),* $(,)? ],
        playback: ($playback:expr),
        order: $order:expr $(,)?
    ) => {
        $crate::profile::ChannelTable {
            inputs: $inputs,
            outputs: &[ $( $crate::profile::OutputPairSpec {
                left: $oleft, right: $oright,
            } ),* ],
            playback_pairs: $playback,
            output_order: $order,
        }
    };
    (
        inputs: [ $( ($iname:literal, $itype:ident) ),* $(,)? ],
        outputs: ($outputs:expr),
        playback: ($playback:expr),
        order: $order:expr $(,)?
    ) => {
        $crate::profile::ChannelTable {
            inputs: &[ $( $crate::profile::InputSpec {
                name: $iname,
                channel_type: $crate::channel::ChannelType::$itype,
            } ),* ],
            outputs: $outputs,
            playback_pairs: $playback,
            output_order: $order,
        }
    };
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceProfile {
    pub id: ProfileId,
    pub model_name: &'static str,
    /// Host connection to the computer.
    pub connection: HostConnection,
    pub channels: &'static ChannelTable,
    pub routing: RoutingMode,
    pub input_ops: OperationSet,
    pub playback_ops: OperationSet,
    pub output_ops: OperationSet,
    pub globals: GlobalSet,
    /// Clock sources offered by the Settings dialog, in order.
    pub clock_sources: &'static [&'static str],
    pub preamps: &'static [PreampSpec],
    pub meters: MeterSpec,
    pub layout: LayoutSpec,
    /// Device-reported layout value (`model+0xc`) when characterised.
    /// TotalMix writes it from the transport's layout callback and uses it to
    /// select the Main-display presence row.
    pub device_layout: Option<u32>,
    /// Output pairs the Main display scans for that layout, when
    /// characterised.  `None` means every output pair.
    pub main_display_pairs: Option<usize>,
    pub requires: Requirements,
    /// Block 5 preset and name tables.
    pub block5: &'static [crate::presets::Block5Table],
    /// Input phase works without an EQ section.
    pub phase_without_eq: bool,
    /// The device has a per-channel width control rather than one global one.
    pub channel_width: bool,
    /// The vendor DSP surface is available.
    pub dsp: bool,
    /// Record-arm (RecordEnable) writes are feature-gated on this
    /// capability in the reference setter; a unit without it refuses
    /// record enables on every family.  Present on the UCX, absent on
    /// the UC and the Babyface Classic.  This is the record-arm feature,
    /// not DURec storage: neither unit has DURec.
    pub record_arm: bool,
    /// Output balance is derived from the two channel volumes of a
    /// linked pair instead of read from a balance register. Measured:
    /// the UC and the Babyface-classic fold pan into per-channel
    /// masters; the UCX stores balance in its own register.
    pub balance_derived: bool,
    /// Line In reference has a separate register for inputs 5–8. When
    /// false, a `set_line_in_ref_58` write lands on the single line-in
    /// reference instead.
    pub line_in_ref_split: bool,
    /// `set_ref_level` is accepted on inputs that have no input-level
    /// switch (their reference leaf only).
    pub ref_level_without_input_level: bool,
    /// Source pan into a destination always uses the equal-power law;
    /// there is no balance pan table for a linked destination.
    pub equal_power_pan_only: bool,
    /// An output's strip-level leaf carries its output reference code
    /// as its factory default, instead of the generic strip default.
    pub output_strip_level_is_ref_code: bool,
    /// Logical USB-MIDI ports the interface carries, one DIN in/out
    /// pair each. Every profile states its count (0 = no MIDI ports),
    /// per the profile table in `docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md` §2.
    pub midi_ports: u8,
}

impl DeviceProfile {
    pub fn input_count(&self) -> usize {
        self.channels.input_count()
    }

    pub fn output_pair_count(&self) -> usize {
        self.channels.output_pair_count()
    }

    /// The factory (profile) name of one channel, if this profile
    /// carries it.
    pub fn factory_channel_name(&self, channel: ChannelId) -> Option<String> {
        match channel {
            ChannelId::Input(i) => self
                .channels
                .inputs
                .get(i)
                .map(|spec| spec.name.to_string()),
            ChannelId::Playback(i) => {
                let spec = self.channels.playback_pairs.get(i / 2)?;
                Some(
                    if i % 2 == 0 {
                        spec.left
                    } else {
                        spec.right
                    }
                    .to_string(),
                )
            }
            ChannelId::Output(i) => {
                let spec = self.channels.outputs.get(i / 2)?;
                Some(
                    if i % 2 == 0 {
                        spec.left
                    } else {
                        spec.right
                    }
                    .to_string(),
                )
            }
        }
    }

    /// Output pairs the Main display scans at one sample rate.  A
    /// characterised profile (`main_display_pairs` set) follows the
    /// ADAT presence rule: four ADAT channels absent at 2x, six at 4x
    /// (UCX: 9/7/6).  Uncharacterised profiles scan every pair.
    pub fn main_display_pairs_at(&self, sample_rate: u32) -> usize {
        if self.main_display_pairs.is_none() {
            return self.output_pair_count();
        }
        let absent_channels: usize = if sample_rate >= 176_400 {
            6
        } else if sample_rate >= 88_200 {
            4
        } else {
            0
        };
        (self.output_pair_count() - absent_channels / 2).max(1)
    }

    pub fn build_inputs(&self) -> Vec<InputChannel> {
        self.channels.build_inputs()
    }

    pub fn build_playbacks(&self) -> Vec<PlaybackChannel> {
        self.channels.build_playbacks()
    }

    pub fn build_outputs(&self) -> Vec<OutputChannel> {
        self.channels.build_outputs()
    }

    pub fn output_order(&self) -> &'static [usize] {
        self.channels.output_order
    }

    pub fn input_op(&self, operation: Operation) -> ReadPolicy {
        self.input_ops.read_policy(operation)
    }

    pub fn playback_op(&self, operation: Operation) -> ReadPolicy {
        self.playback_ops.read_policy(operation)
    }

    pub fn output_op(&self, operation: Operation) -> ReadPolicy {
        self.output_ops.read_policy(operation)
    }

    /// Compatibility view for the current UI. The profile is the source;
    /// this is derived and removed when the UI reads operations directly.
    pub fn capabilities(&self) -> DeviceCapabilities {
        let has_input = |op| self.input_ops.contains(op);
        let has_playback = |op| self.playback_ops.contains(op);
        let has_output = |op| self.output_ops.contains(op);
        let has_global = |control| self.globals.contains(control);
        DeviceCapabilities {
            protocol_features: self.dsp,
            eq: has_input(Operation::Eq) || has_output(Operation::Eq),
            low_cut: has_input(Operation::LowCut) || has_output(Operation::LowCut),
            loopback: has_output(Operation::Loopback),
            no_trim: has_output(Operation::NoTrim),
            record_arm: self.record_arm,
            talkback: has_global(GlobalControl::Talkback),
            dim: has_global(GlobalControl::Dim),
            speaker_b: has_global(GlobalControl::SpeakerB),
            cue: has_output(Operation::Cue),
            control_room: has_global(GlobalControl::Dim)
                || has_global(GlobalControl::Talkback)
                || has_global(GlobalControl::SpeakerB),
            phase: has_input(Operation::Phase),
            phase_without_eq: self.phase_without_eq,
            output_phase: has_output(Operation::Phase),
            output_balance: has_output(Operation::Balance),
            output_balance_derived: self.balance_derived,
            midi_ports: self.midi_ports,
            stereo_split: has_input(Operation::Link)
                || has_playback(Operation::Link)
                || has_output(Operation::Link),
            matrix_cells: self.routing == RoutingMode::Cell,
            class_compliant: false,
            input_phantom: self.preamps.iter().any(|p| p.phantom),
            input_pad: self.preamps.iter().any(|p| p.pad),
            input_level: self.preamps.iter().any(|p| p.level),
            input_autoset: self.preamps.iter().any(|p| p.autoset),
            dynamics: has_input(Operation::Dynamics) || has_output(Operation::Dynamics),
            fx: has_input(Operation::FxSend)
                && has_playback(Operation::FxSend)
                && has_output(Operation::FxReturn),
            pitch: has_global(GlobalControl::Pitch),
            width: (has_input(Operation::Width) || has_playback(Operation::Width))
                && !self.channel_width,
            channel_width: self.channel_width,
            ms_proc: has_input(Operation::Ms) || has_playback(Operation::Ms),
            an12: has_global(GlobalControl::An12Link),
            // The global Input Link is a distinct AN1/2 preamp link, not the
            // per-pair stereo link expressed by Operation::Link. No backend
            // implements it yet.
            input_link: false,
            eq_for_record: has_global(GlobalControl::EqForRecord),
            optical_out: has_global(GlobalControl::OpticalFormat),
            word_clock_termination: has_global(GlobalControl::WordClockTermination),
        }
    }
}
