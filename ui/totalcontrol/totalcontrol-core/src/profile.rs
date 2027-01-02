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

/// The gain maximum of one preamp row. A fixed maximum is one
/// value on every unit. A version-gated maximum takes the below
/// value under the threshold version and the at-or-above value from
/// the threshold. Both branches share the row's gain step and
/// switches; only the maximum depends on the version.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GainMax {
    Fixed(f32),
    VersionGated {
        threshold: u32,
        below: f32,
        at_or_above: f32,
    },
}

impl GainMax {
    /// The maximum for a reported version word. No reported version
    /// resolves to the at-or-above branch: the reference host's
    /// version word starts at 1000 before any upload has been parsed.
    pub fn resolve(self, version: Option<u32>) -> f32 {
        match self {
            GainMax::Fixed(value) => value,
            GainMax::VersionGated {
                threshold,
                below,
                at_or_above,
            } => {
                if version.is_none_or(|v| v >= threshold) {
                    at_or_above
                } else {
                    below
                }
            }
        }
    }
}

/// One input's preamp data.
#[derive(Debug, Clone, Copy)]
pub struct PreampSpec {
    pub input: usize,
    pub gain_min: f32,
    pub gain_max: GainMax,
    pub gain_step: f32,
    pub phantom: bool,
    pub pad: bool,
    pub instrument: bool,
    pub level: bool,
    pub autoset: bool,
    /// Read policy for gain and the switches.
    pub read: ReadPolicy,
}

impl PreampSpec {
    /// The gain maximum resolved for a reported version word.
    pub fn gain_max_at(self, version: Option<u32>) -> f32 {
        self.gain_max.resolve(version)
    }

    /// The row with its gain maximum resolved to a fixed value for
    /// a reported version word.
    pub fn resolved(self, version: Option<u32>) -> PreampSpec {
        PreampSpec {
            gain_max: GainMax::Fixed(self.gain_max_at(version)),
            ..self
        }
    }
}

/// The sample-rate band of a channel topology. Single is the
/// 44.1/48 kHz family, double is the 88.2/96 kHz family and quad is
/// the 176.4/192 kHz family. Channel presence tables are stated per
/// band: optical (ADAT) channels fall away under S/MUX as the band
/// rises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateBand {
    Single,
    Double,
    Quad,
}

impl RateBand {
    pub fn from_rate_hz(rate_hz: u32) -> RateBand {
        if rate_hz >= 176_400 {
            RateBand::Quad
        } else if rate_hz >= 88_200 {
            RateBand::Double
        } else {
            RateBand::Single
        }
    }

    /// The band's index in a per-band table: single 0, double 1,
    /// quad 2.
    pub fn index(self) -> usize {
        match self {
            RateBand::Single => 0,
            RateBand::Double => 1,
            RateBand::Quad => 2,
        }
    }
}

/// Present channel counts in one rate band: input channels,
/// playback pairs and output pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateBandCounts {
    pub inputs: usize,
    pub playback_pairs: usize,
    pub output_pairs: usize,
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
    Unified,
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
    MadifaceXt,
    MadifaceXtUsb2,
    UfxIiiUsb2,
    UfxPlusUsb2,
    DigifaceAvb,
    RmeUsbIo,
    UsbMadi,
}

impl ProfileId {
    pub const ALL: [ProfileId; 29] = [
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
        ProfileId::MadifaceXt,
        ProfileId::MadifaceXtUsb2,
        ProfileId::UfxIiiUsb2,
        ProfileId::UfxPlusUsb2,
        ProfileId::DigifaceAvb,
        ProfileId::RmeUsbIo,
        ProfileId::UsbMadi,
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
            ProfileId::MadifaceXt => "madiface_xt",
            ProfileId::MadifaceXtUsb2 => "madiface_xt_usb2",
            ProfileId::UfxIiiUsb2 => "ufx_iii_usb2",
            ProfileId::UfxPlusUsb2 => "ufx_plus_usb2",
            ProfileId::DigifaceAvb => "digiface_avb",
            ProfileId::RmeUsbIo => "rme_usb_io",
            ProfileId::UsbMadi => "usb_madi",
        }
    }

    /// The profile id whose [`ProfileId::label`] is `label`, exactly.
    /// `None` for a label no profile in the table carries, so a peer
    /// serving a newer profile table resolves to no profile here
    /// instead of silently taking another model's topology.
    pub fn from_label(label: &str) -> Option<ProfileId> {
        ProfileId::ALL.iter().copied().find(|id| id.label() == label)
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
            ProfileId::UfxIii | ProfileId::UfxIiiUsb2 => 0x28,
            ProfileId::UfxPlus | ProfileId::UfxPlusUsb2 => 0x1c,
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
            ProfileId::MadifaceXt | ProfileId::MadifaceXtUsb2 => 0x08,
            ProfileId::DigifaceAvb => 0x1e,
            ProfileId::RmeUsbIo => 0x29,
            ProfileId::UsbMadi => 0x2c,
        }
    }

    /// The reference host's pure capability mask for one
    /// channel (host `14005d3d0`, ported). `group` is 0 for
    /// input, 1 for playback and
    /// 2 for output, and `channel` is the zero-based channel
    /// index within the group. `version` is the firmware
    /// version word; an unreported version resolves as the
    /// reference host's constructor default 1000, above every
    /// threshold in the table. Channels above `0x101` and
    /// other groups return 0. Each Global OSC strip field
    /// sends when its required bit is set in this mask (the
    /// sending gate additionally ORs group and bulk bits; the
    /// assignment-table OR is a separate, unmodelled term).
    pub fn capability_mask(self, group: u8, channel: usize, version: Option<u32>) -> u32 {
        let product = self.tmfx_product();
        if channel > 0x101 {
            return 0;
        }
        let v = version.unwrap_or(1000);
        let ch = channel;
        match group {
            0 => match product {
                3 => {
                    if (2..4).contains(&ch) {
                        if v == 0 {
                            0x31
                        } else {
                            0x51
                        }
                    } else if ch < 2 {
                        0xc
                    } else {
                        0
                    }
                }
                4 => {
                    if (8..12).contains(&ch) {
                        0x20039c
                    } else if ch >= 8 {
                        0x380
                    } else {
                        0x3c0
                    }
                }
                5 => {
                    if ch == 0 {
                        0x18a
                    } else if ch == 1 {
                        0x19a
                    } else {
                        0x180
                    }
                }
                6 => {
                    if ch < 2 {
                        0x20038c
                    } else if ch < 4 {
                        0x2007d0
                    } else if ch < 8 {
                        0x3c0
                    } else {
                        0x380
                    }
                }
                7 => 0x380,
                8 => {
                    if ch < 2 {
                        if v > 0x34 {
                            0x8200388
                        } else {
                            0x20038a
                        }
                    } else {
                        0x380
                    }
                }
                10 => {
                    if (8..12).contains(&ch) {
                        0x398
                    } else if ch >= 8 {
                        0x380
                    } else {
                        0x4000780
                    }
                }
                0xb | 0xc | 0xd | 0xe | 0xf | 0x10 | 0x11 | 0x12 | 0x14 => 0x800000,
                0x1b | 0x1d => {
                    if ch < 2 {
                        if product == 0x1b && v >= 0x7f {
                            0x20009a8
                        } else {
                            0x20001a8
                        }
                    } else if ch >= 4 {
                        0x180
                    } else if product == 0x1b && v > 0xca {
                        0x10001d0
                    } else {
                        0x1400190
                    }
                }
                0x1c | 0x1f | 0x28 => {
                    if (8..12).contains(&ch) {
                        0x208398
                    } else if ch >= 8 {
                        0x380
                    } else {
                        0x4000780
                    }
                }
                0x22 | 0x23 => {
                    if ch < 8 {
                        0x4000500
                    } else {
                        0x100
                    }
                }
                0x24 | 0x25 => {
                    let mut mask: u32 = if ch > 1 { 0x100 } else { 0x8200108 };
                    if product == 0x25 {
                        mask |= 0x380;
                    }
                    if ch > 1 {
                        if ch < 4 {
                            mask |= 0x600010;
                        } else if ch < 8 {
                            mask |= 0x4000000;
                        }
                    }
                    if (2..8).contains(&ch) {
                        mask | if v < 0x19 { 0x400 } else { 0x1000 }
                    } else {
                        mask
                    }
                }
                0x26 => {
                    if (4..6).contains(&ch) {
                        0x8200928
                    } else {
                        0x100
                    }
                }
                0x2b => {
                    let base: u32 = if ch > 3 { 0x380 } else { 0x200380 };
                    if ch < 2 {
                        base | 0x8000828
                    } else if ch < 4 {
                        base | 0x401010
                    } else {
                        base
                    }
                }
                _ => 0,
            },
            1 => match product {
                4 | 5 | 6 | 7 | 8 | 10 | 0x1b | 0x1c | 0x1d | 0x1f | 0x25 | 0x28 | 0x2b => 0x80,
                0xb | 0xc | 0xd | 0xe | 0xf | 0x10 | 0x11 | 0x12 | 0x14 => 0x800000,
                _ => 0,
            },
            2 => {
                let bit28: u32 = 0x1000_0000;
                match product {
                    3 | 0x29 => 0x80000,
                    4 => {
                        let mut m: u32 = if ch < 2 { 0x60300 } else { 0x40300 };
                        if (2..8).contains(&ch) {
                            m |= 0x10000;
                        } else if (8..12).contains(&ch) {
                            m |= 0x100000;
                        }
                        m | 0x80000
                    }
                    5 => {
                        if (2..4).contains(&ch) {
                            0x40100
                        } else {
                            0xc0100
                        }
                    }
                    6 => (if ch < 7 { 0x50300 } else { 0x40300 }) | 0x80000,
                    7 => {
                        let base: u32 = if (2..4).contains(&ch) { 0x40300 } else { 0xc0300 };
                        if v >= 0x20 {
                            base | bit28
                        } else {
                            base
                        }
                    }
                    8 => {
                        let base: u32 = if (4..6).contains(&ch) { 0x40300 } else { 0xc0300 };
                        if v < 0x35 {
                            base
                        } else {
                            let add: u32 = if ch <= 1 { 0x10020000 } else { bit28 };
                            if ch == 4 {
                                base | add | 0x100000
                            } else {
                                base | add
                            }
                        }
                    }
                    9 | 0x1e | 0x21 | 0x27 | 0x2c => {
                        if ch > 0x7f {
                            0
                        } else {
                            0x80000
                        }
                    }
                    10 => {
                        let base: u32 = if ch < 8 { 0x50300 } else { 0x40300 };
                        base | if v >= 0x1c { 0x10080000 } else { 0x80000 }
                    }
                    0xb => {
                        if ch < 0x1a {
                            0x880000
                        } else {
                            0x800000
                        }
                    }
                    0xc => {
                        if ch < 0x12 {
                            0x880000
                        } else {
                            0x800000
                        }
                    }
                    0xd | 0xf | 0x10 | 0x11 | 0x12 => 0x880000,
                    0xe | 0x14 => 0x800000,
                    0x1b | 0x1d => 0xc0100,
                    0x1c | 0x1f | 0x28 => {
                        let mut acc: u32 = 0;
                        if product == 0x28 && v > 9 {
                            acc |= bit28;
                        }
                        if product != 0x1c && v > 0xe {
                            acc |= bit28;
                        }
                        let mut m: u32 = acc | bit28;
                        if v < 0x2f {
                            m = acc;
                        }
                        m |= if ch > 1 { 0x40300 } else { 0x60300 };
                        if (2..8).contains(&ch) {
                            m |= 0x10000;
                        } else if ch == 8 || ch == 10 {
                            m |= 0x100000;
                        }
                        m | 0x80000
                    }
                    0x20 => {
                        if ch > 0x1f {
                            0
                        } else {
                            0x80000
                        }
                    }
                    0x22 => {
                        let base: u32 = if ch < 0x18 { 0x80100 } else { 0x100 };
                        let mut m: u32 = if ch <= 7 { base | 0x10000 } else { base };
                        if ch == 0x18 {
                            m |= 0x100000;
                        }
                        m
                    }
                    0x23 => {
                        let base: u32 = if ch < 0x28 { 0x80100 } else { 0x100 };
                        let mut m: u32 = if ch <= 7 { base | 0x10000 } else { base };
                        if ch == 0x28 {
                            m |= 0x100000;
                        }
                        m
                    }
                    0x24 | 0x25 => {
                        let hi: u32 = if product == 0x25 {
                            if v > 0x1b {
                                0x10040300
                            } else {
                                0x40300
                            }
                        } else {
                            0
                        };
                        let lo: u32 = if ch > 5 { 0x80100 } else { 0x90100 };
                        let mut m = hi | lo;
                        if ch == 6 {
                            m |= 0x100000;
                        }
                        m
                    }
                    0x26 => {
                        let mut m: u32 = if (6..8).contains(&ch) { 0x100 } else { 0x80100 };
                        if (4..6).contains(&ch) {
                            m |= 0x10000;
                        }
                        if ch == 6 {
                            m |= 0x100000;
                        }
                        m
                    }
                    0x2b => {
                        let base: u32 = if ch < 3 { 0x10100200 } else { 0x10000200 };
                        base | 0xc0100
                    }
                    _ => 0x80000,
                }
            }
            _ => 0,
        }
    }

    /// The input-gain floor in dB: the dead-zone edge below the
    /// first usable gain step. The capability mask bit for the
    /// channel sets it — bit 2 gives 10 dB, bit 1 gives 9 dB,

    /// bit 15 gives 8 dB, and bit 27 gives 8 dB while the
    /// instrument input is active. MADIface XT carries bit 1
    /// below version 0x35 and bit 27 at and above it. Zero means
    /// no floor. An unreported version resolves above the
    /// threshold, as in `GainMax::resolve`.
    pub fn gain_floor_db(
        self,
        input: usize,
        version: Option<u32>,
        instrument_active: bool,
    ) -> f32 {
        match self.tmfx_product() {
            0x03 | 0x06 => {
                if input < 2 {
                    10.0
                } else {
                    0.0
                }
            }
            0x04 => {
                if (8..12).contains(&input) {
                    10.0
                } else {
                    0.0
                }
            }
            0x05 => {
                if input < 2 {
                    9.0
                } else {
                    0.0
                }
            }
            0x08 => {
                if input >= 2 {
                    0.0
                } else if version.is_some_and(|v| v < 0x35) {
                    9.0
                } else if instrument_active {
                    8.0
                } else {
                    0.0
                }
            }
            0x1c | 0x1f | 0x28 => {
                if (8..12).contains(&input) {
                    8.0
                } else {
                    0.0
                }
            }
            0x24 | 0x25 | 0x2b => {
                if input < 2 && instrument_active {
                    8.0
                } else {
                    0.0
                }
            }
            0x26 => {
                if (4..6).contains(&input) && instrument_active {
                    8.0
                } else {
                    0.0
                }
            }
            _ => 0.0,
        }
    }

    /// The reference host's settings class for this profile.
    /// Derived from the product id in this one place, following the
    /// reference host's product-to-class factory table. Gates that
    /// the reference host keys on the settings class are stated once
    /// for the class, not once per profile.
    pub fn settings_class(self) -> SettingsClass {
        match self.tmfx_product() {
            0x03 | 0x05 | 0x1b | 0x1d => SettingsClass::UcBf,
            0x04 | 0x06 | 0x0a => SettingsClass::UcxUfx,
            0x1c | 0x1f | 0x28 => SettingsClass::UfxP,
            0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x2b => SettingsClass::UsbH19,
            0x1e | 0x21 | 0x27 | 0x29 => SettingsClass::Df,
            0x08 | 0x09 | 0x20 | 0x2c => SettingsClass::Hm,
            product => unreachable!("no settings class for product {product:#x}"),
        }
    }

    /// The reference host's serving connection (IO) class for this
    /// profile. Derived from the product id in this one place,
    /// following the reference host's per-class device claim lists.
    /// All profiles here use the USB host connection, so the USB
    /// claim list governs; the Thunderbolt claim of the UFX+ by the
    /// `UfxPtb` class carries no profile.
    pub fn io_class(self) -> IoClass {
        match self.tmfx_product() {
            0x03 => IoClass::Uc,
            0x04 => IoClass::Ux,
            0x05 | 0x1b => IoClass::Bf,
            0x06 | 0x24 | 0x25 | 0x2b => IoClass::Ucx,
            0x0a => IoClass::Ff802,
            0x08 | 0x09 | 0x1c | 0x1d | 0x1e | 0x1f | 0x20 | 0x21 | 0x22 | 0x23 | 0x26 | 0x27
            | 0x28 | 0x29 | 0x2c => IoClass::MfxtUsb3,
            product => unreachable!("no IO class for product {product:#x}"),
        }
    }

    /// Which remote controls the unit itself forwards to the
    /// host. Derived from the product id in this one place,
    /// following the reference host's per-class receive laws:
    /// the UcxUfx class carries the mini-DIN word (the 802 alone
    /// also carries the forwarded ARC USB words, at generation
    /// `0x14` or above); the UfxP and UsbH19 classes carry the
    /// forwarded ARC USB words; the Hm class carries both words
    /// (the mini-DIN law below generation `0x35`); the UcBf and
    /// Df classes carry no forwarded remote words.
    pub fn remote_forwarding(self) -> RemoteForwarding {
        match self.settings_class() {
            SettingsClass::UcBf | SettingsClass::Df => RemoteForwarding {
                din_arc: false,
                arc_usb_forwarded: false,
            },
            SettingsClass::UcxUfx => RemoteForwarding {
                din_arc: true,
                arc_usb_forwarded: self.tmfx_product() == 0x0a,
            },
            SettingsClass::UfxP | SettingsClass::UsbH19 => RemoteForwarding {
                din_arc: false,
                arc_usb_forwarded: true,
            },
            SettingsClass::Hm => RemoteForwarding {
                din_arc: true,
                arc_usb_forwarded: true,
            },
        }
    }

    /// How the unit reports its stored state at connect. Derived from
    /// the product id in this one place, following the reference
    /// host's per-class upload receivers: each settings class has one
    /// startup state transfer. The word values are stated once here,
    /// as named protocol-class data; call sites read them from this
    /// store and never carry the literals themselves.
    pub fn startup_capture(self) -> StartupCapture {
        match self.tmfx_product() {
            // Fireface UC: no state dump; the device-settings group is
            // read strictly from its register words before any write.
            0x03 => StartupCapture::DeviceSettings,
            // The word-transport settings classes receive the stored
            // state as a requested word dump. The UcxUfx class is
            // verified on the UCX (request, sentinel, word count);
            // the UsbH19 class carries the words its reference-host
            // receive dispatcher decodes, with no word count stated
            // until a unit measures one (sentinel plus drained-batch
            // stability decides).
            0x06 => StartupCapture::WordDump(WordDumpSpec {
                request: (0x3f99, 0x0812),
                completion_sentinel: 0x3d46,
                minimum_words: 1500,
                window_ticks: 69,
                decoder: DumpDecoder::UcxUfx,
            }),
            // Products `0x04` and `0x0a` share the request and
            // sentinel; no word count is stated for them, so
            // sentinel plus drained-batch stability decides.
            0x04 | 0x0a => StartupCapture::WordDump(WordDumpSpec {
                request: (0x3f99, 0x0812),
                completion_sentinel: 0x3d46,
                minimum_words: 0,
                window_ticks: 69,
                decoder: DumpDecoder::UcxUfx,
            }),
            0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x2b => StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3080,
                minimum_words: 0,
                window_ticks: 169,
                decoder: DumpDecoder::UsbH19,
            }),
            // The UfxP class requests the same packed word as the
            // UsbH19 class. Its version word is `0x3200`.
            0x1c | 0x1f | 0x28 => StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3200,
                minimum_words: 0,
                window_ticks: 179,
                decoder: DumpDecoder::UfxP,
            }),
            // The Hm class requests the same packed word as the
            // UsbH19 and UfxP classes, on product `0x08` only. Its
            // version word is `0x3cb6`.
            0x08 => StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3cb6,
                minimum_words: 0,
                window_ticks: 179,
                decoder: DumpDecoder::Hm,
            }),
            // The Df class and the remaining Hm products report no
            // stored state at connect: no startup word dump is
            // requested or received for them. Babyface-classic,
            // Babyface Pro and MADIface Pro likewise carry no
            // startup transfer; the classic is verified dump-less.
            0x05 | 0x09 | 0x1b | 0x1d | 0x1e | 0x20 | 0x21 | 0x27 | 0x29 | 0x2c => {
                StartupCapture::None
            }
            product => unreachable!("no startup capture for product {product:#x}"),
        }
    }

    /// The queued-send decoder of this profile, when the profile
    /// reports no startup dump and sends matrix cells through the
    /// queued cell law: the Hm products `0x09`, `0x20` and `0x2c`,
    /// the MADIface Pro `0x1d` (UcBf class, queued cell law for
    /// this product only), and every Df product. `None` for every
    /// other profile.
    pub fn queued_dump_decoder(self) -> Option<DumpDecoder> {
        match self.tmfx_product() {
            0x09 | 0x1d | 0x20 | 0x2c => Some(DumpDecoder::Hm),
            0x1e | 0x21 | 0x27 | 0x29 => Some(DumpDecoder::Df),
            _ => None,
        }
    }
}

/// The named words of a requested word-dump startup transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordDumpSpec {
    /// The `(register, value)` write that requests the dump.
    pub request: (u16, u16),
    /// A global word present only at the end of a complete dump.
    pub completion_sentinel: u16,
    /// The smallest word count a complete dump carries. Zero states
    /// no count law; sentinel and stability decide alone.
    pub minimum_words: usize,
    /// The reference host's receive-window ticks after the request
    /// (its finish call runs at countdown 1). One tick is about
    /// 15.625 ms there. This states the window only; it never decides
    /// completion.
    pub window_ticks: u32,
    /// The generalized decoder for this class's stream. Class data
    /// lives here once; the decoder in `fireface::dump` reads it.
    pub decoder: DumpDecoder,
}

/// Which generalized word-dump decoder a class uses. The decoder is
/// the intermediate stage between the raw received stream and the
/// populated data model: it unpacks stream words, classifies each
/// address, and extracts the version word, before normal operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpDecoder {
    /// UCX/UFX class: words arrive as address/value pairs.
    UcxUfx,
    /// Packed 32-bit stream: address bits 16..30, value low 16,
    /// parity bit 31.
    UsbH19,
    /// Packed 32-bit stream, divisor `0x30`.
    UfxP,
    /// Packed 32-bit stream, divisor `0x26` (product `0x08` only).
    Hm,
    /// Df class: no startup dump and no descriptor registers.
    /// Matrix sends use the queued cell law of the Hm class.
    Df,
}

impl WordDumpSpec {
    /// The liveness bound on one capture: the reference window plus
    /// an extra 50% margin. Reaching it ends the wait as an incomplete
    /// capture; it accepts nothing. A healthy capture finishes its
    /// proof well inside it.
    pub fn capture_outer_bound(&self) -> std::time::Duration {
        // Ticks are 15.625 ms (15_625 µs); the bound is 3/2 of the window.
        std::time::Duration::from_micros(u64::from(self.window_ticks) * 15_625 * 3 / 2)
    }
}

/// How one profile's unit reports its stored state before the first
/// device write. The shared startup flow branches on this outcome,
/// never on a model or product name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupCapture {
    /// The unit emits its stored state as a word dump on request.
    WordDump(WordDumpSpec),
    /// The unit reports a device-settings group by register reads;
    /// there is no dump and no mixer readback.
    DeviceSettings,
    /// The unit reports no stored state at connect.
    None,
}

/// A reference-host settings class. The variants name the class by
/// its model stem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsClass {
    /// `CUCBFDevSettings`: UC, Babyface, Babyface Pro, MADIface Pro.
    UcBf,
    /// `CUCXUFXDevSettings`: UCX, UFX, Fireface 802.
    UcxUfx,
    /// `CUFXPDevSettings`: UFX+, UFX II, UFX III.
    UfxP,
    /// `CUSBH19DevSettings`: Multiface III, Multiface Dante, UC II,
    /// UCX II, Digiface AES, Babyface Pro FX.
    UsbH19,
    /// `CDFDevSettings`: Digiface AVB, Digiface Dante, Digiface
    /// Ravenna, RME USB.IO.
    Df,
    /// `CHMDevSettings`: MADIface XT, MADIface USB, Digiface USB,
    /// USB.MADI.
    Hm,
}

/// A reference-host serving connection class. The variants name the
/// class by its model stem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IoClass {
    /// `CCardIOUC`: Fireface UC.
    Uc,
    /// `CCardIOUX`: Fireface UFX over USB.
    Ux,
    /// `CCardIOBF`: Babyface, Babyface Pro.
    Bf,
    /// `CCardIOUCX`: UCX, UC II, UCX II, Babyface Pro FX.
    Ucx,
    /// `CCardIOFF802`: Fireface 802.
    Ff802,
    /// `CCardIOMfxtUsb3`: the USB3 MADIface/multiface family.
    MfxtUsb3,
    /// `CCardIOUFXpTb`: UFX+ over Thunderbolt. No profile carries
    /// this class; every profile here uses the USB host connection.
    UfxPtb,
}

/// Which remote controls the unit itself forwards to the host.
///
/// The original ARC on the mini-DIN REMOTE jack and an ARC USB in
/// the unit's own USB socket reach the host through the unit: the
/// firmware forwards their key and encoder words in the unit's
/// word stream, and the host executes the stored assignments.
/// An ARC USB on a host USB port is a different path: it is a USB
/// MIDI device of the host and never enters the unit's word
/// stream. Both paths execute through the one shared assignment
/// executor against the same command vocabulary; they differ in
/// the bank whose assignments they run (device bank for the
/// mini-DIN keys, PC bank for the ARC USB keys) and in the wire
/// words that carry them.
///
/// Derived from the product id in this one place, following the
/// reference host's per-class forwarded-remote receive laws.
/// The flags state which forwarded words the profile's receive
/// class carries. Generation can select between the two laws
/// inside one class (Fireface 802 at generation `0x14`, the Hm
/// class at generation `0x35`); the runtime branch laws are in
/// the device protocol specifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RemoteForwarding {
    /// The unit forwards the original ARC (mini-DIN) key and
    /// encoder word: device-bank keys Prog and A to F.
    pub din_arc: bool,
    /// The unit forwards an ARC USB plugged into its own USB
    /// socket: PC-bank keys 1 to 15 and the footswitch, with
    /// their encoder word.
    pub arc_usb_forwarded: bool,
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
    /// The interconnect this output pair carries. The mixer model
    /// derives its output channel kind from this value: a Phones
    /// pair is a headphone output, an ADAT pair is digital optical.
    /// The `channel_table!` macro defaults pairs written as bare
    /// name tuples to `Line`; profiles whose pairs carry another
    /// interconnect state it explicitly.
    pub kind: ChannelType,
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
                kind: $crate::channel::ChannelType::Line,
            } ),* ],
            playback_pairs: &[ $( $crate::profile::OutputPairSpec {
                left: $pleft, right: $pright,
                kind: $crate::channel::ChannelType::Line,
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
                kind: $crate::channel::ChannelType::Line,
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
    (
        inputs: [ $( ($iname:literal, $itype:ident) ),* $(,)? ],
        outputs: ($outputs:expr),
        playback: [ $( ($pleft:literal, $pright:literal) ),* $(,)? ],
        order: $order:expr $(,)?
    ) => {
        $crate::profile::ChannelTable {
            inputs: &[ $( $crate::profile::InputSpec {
                name: $iname,
                channel_type: $crate::channel::ChannelType::$itype,
            } ),* ],
            outputs: $outputs,
            playback_pairs: &[ $( $crate::profile::OutputPairSpec {
                left: $pleft, right: $pright,
                kind: $crate::channel::ChannelType::Line,
            } ),* ],
            output_order: $order,
        }
    };
    (
        inputs: ($inputs:expr),
        outputs: ($outputs:expr),
        playback: ($playback:expr),
        order: $order:expr $(,)?
    ) => {
        $crate::profile::ChannelTable {
            inputs: $inputs,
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
    /// Output pairs the Main display scans at 1x, 2x and 4x, when
    /// characterised.  `None` means every output pair at every rate.
    pub main_display_pairs: Option<[usize; 3]>,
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
    /// Monitor Phones paths the device carries, beyond the Main
    /// path and the Main B path (which follows the `SpeakerB` global).
    /// TMFX carries four Phones slots on every product (block-3
    /// properties `0x0013` to `0x0016`). Profiles state four.
    /// Zero keeps the legacy derivation from Phones-kind output pairs.
    pub phones_paths: u8,
    /// Host-DSP load weights for this device, in percent at the
    /// 44.1/48 kHz reference rates. Zero weights mean no measured
    /// law; the computed load is then 0.
    pub dsp_weights: DspWeights,
}

/// Per-pair host-DSP load weights, in percent at the 44.1/48 kHz
/// reference rates. TMFX-local displays source a device-reported
/// load byte from the class upload word. These weights fit that
/// display host-side. Measured on the Fireface UCX against the
/// TotalMix FX load display (TD block-5 property `0x0003`) at
/// 44.1, 48 and 96 kHz: dynamics, EQ and Auto Level count per
/// enabled input-or-output stereo pair; low cut counts in units
/// of two pairs (ceil(pairs / 2)); playback strips carry no
/// EQ/dynamics records and count zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DspWeights {
    pub reverb: f32,
    pub echo: f32,
    pub dynamics: f32,
    pub eq: f32,
    pub auto_level: f32,
    pub low_cut_unit: f32,
}

impl DspWeights {
    pub const ZERO: Self = Self {
        reverb: 0.0,
        echo: 0.0,
        dynamics: 0.0,
        eq: 0.0,
        auto_level: 0.0,
        low_cut_unit: 0.0,
    };
}

/// Enabled-feature pair counts feeding the DSP load law.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DspCounts {
    pub reverb_on: bool,
    pub echo_on: bool,
    /// Input plus output stereo pairs with dynamics on.
    pub dynamics_pairs: u32,
    /// Input plus output stereo pairs with EQ on.
    pub eq_pairs: u32,
    /// Input plus output stereo pairs with Auto Level on.
    pub auto_level_pairs: u32,
    /// Input plus output stereo pairs with low cut on.
    pub low_cut_pairs: u32,
}

impl DeviceProfile {
    /// The reference host's settings class of this profile.
    pub fn settings_class(&self) -> SettingsClass {
        self.id.settings_class()
    }

    /// The reference host's serving connection class of this profile.
    pub fn io_class(&self) -> IoClass {
        self.id.io_class()
    }

    /// Which remote controls the unit itself forwards to the host.
    pub fn remote_forwarding(&self) -> RemoteForwarding {
        self.id.remote_forwarding()
    }

    /// How the unit reports its stored state at connect.
    pub fn startup_capture(&self) -> StartupCapture {
        self.id.startup_capture()
    }

    pub fn input_count(&self) -> usize {
        self.channels.input_count()
    }

    pub fn output_pair_count(&self) -> usize {
        self.channels.output_pair_count()
    }

    /// The host-computed DSP load percentage for the given enabled
    /// counts at the given sample rate. The device reports no load
    /// word; TotalMix FX computes this value host-side from the
    /// same counts. Strip weights scale with the sample rate above
    /// 48 kHz; the FX (reverb/echo) component scales sublinearly.
    /// Rates 32, 64, 88.2, 128, 176.4 and 192 kHz are unmeasured;
    /// the factors there are the fitted law's extrapolation.
    pub fn dsp_load_percent(&self, counts: DspCounts, rate_hz: u32) -> u8 {
        let w = &self.dsp_weights;
        let fx = (counts.reverb_on as u32 as f32) * w.reverb
            + (counts.echo_on as u32 as f32) * w.echo;
        let low_cut_units = (counts.low_cut_pairs + 1) / 2;
        let strips = counts.dynamics_pairs as f32 * w.dynamics
            + counts.eq_pairs as f32 * w.eq
            + counts.auto_level_pairs as f32 * w.auto_level
            + low_cut_units as f32 * w.low_cut_unit;
        let rate = if rate_hz == 0 { 44_100 } else { rate_hz };
        let (fx_factor, strip_factor) = if rate <= 48_000 {
            (1.0, 1.0)
        } else {
            let s = rate as f32 / 44_100.0;
            (s.powf(0.645), s)
        };
        let total = fx * fx_factor + strips * strip_factor;
        (total + 0.5).floor().clamp(0.0, 100.0) as u8
    }

    /// Enabled-feature counts for [`Self::dsp_load_percent`] from a
    /// live scene at the given sample rate. Pairs are formed by
    /// list position, two channels per pair. A pair counts a
    /// feature when either side carries it. The input and output
    /// rows count. Playback rows never count. Above 48 kHz the
    /// ADAT pairs that S/MUX makes inactive do not count: the
    /// first two ADAT pairs at double rates, the first ADAT pair
    /// at quadruple rates. An output pair is an ADAT pair when
    /// either side carries the factory name of an ADAT-typed input
    /// in this profile's channel table.
    pub fn dsp_counts(
        &self,
        inputs: &[InputChannel],
        outputs: &[OutputChannel],
        settings: &crate::device::DeviceSettings,
        rate_hz: u32,
    ) -> DspCounts {
        let adat_limit = if rate_hz <= 48_000 {
            usize::MAX
        } else if rate_hz <= 96_000 {
            2
        } else {
            1
        };
        let adat_output_names: Vec<&str> = self
            .channels
            .inputs
            .iter()
            .filter(|i| i.channel_type == ChannelType::ADAT)
            .map(|i| i.name)
            .collect();
        let mut counts = DspCounts {
            reverb_on: settings.reverb.is_some_and(|r| r.on),
            echo_on: settings.echo.is_some_and(|e| e.on),
            ..Default::default()
        };
        let mut add = |dyn_on: bool, auto_level: bool, eq_on: bool, low_cut: bool| {
            if dyn_on {
                counts.dynamics_pairs += 1;
            }
            if auto_level {
                counts.auto_level_pairs += 1;
            }
            if eq_on {
                counts.eq_pairs += 1;
            }
            if low_cut {
                counts.low_cut_pairs += 1;
            }
        };
        let mut adat_ordinal = 0usize;
        for pair in inputs.chunks(2) {
            if pair[0].channel_type == ChannelType::ADAT {
                adat_ordinal += 1;
                if adat_ordinal > adat_limit {
                    continue;
                }
            }
            add(
                pair.iter().any(|c| c.dynamics.is_some_and(|d| d.on)),
                pair.iter().any(|c| c.dynamics.is_some_and(|d| d.auto_level)),
                pair.iter().any(|c| c.eq.is_some_and(|e| e.enabled)),
                pair.iter().any(|c| c.eq.is_some_and(|e| e.low_cut_enabled)),
            );
        }
        let mut adat_ordinal = 0usize;
        for pair in outputs.chunks(2) {
            if pair.iter().any(|c| adat_output_names.contains(&c.name.as_str())) {
                adat_ordinal += 1;
                if adat_ordinal > adat_limit {
                    continue;
                }
            }
            add(
                pair.iter().any(|c| c.dynamics.is_some_and(|d| d.on)),
                pair.iter().any(|c| c.dynamics.is_some_and(|d| d.auto_level)),
                pair.iter().any(|c| c.eq.is_some_and(|e| e.enabled)),
                pair.iter().any(|c| c.eq.is_some_and(|e| e.low_cut_enabled)),
            );
        }
        counts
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
    /// characterised profile carries the present-pair count at 1x, 2x
    /// and 4x.  Uncharacterised profiles scan every pair.
    pub fn main_display_pairs_at(&self, sample_rate: u32) -> usize {
        match self.main_display_pairs {
            None => self.output_pair_count(),
            Some(counts) => counts[RateBand::from_rate_hz(sample_rate).index()].max(1),
        }
    }

    /// Present channel counts at one sample rate. The band is the
    /// single/double/quadruple band of the rate. Present output
    /// pairs follow [`Self::main_display_pairs_at`]. Present inputs
    /// drop the ADAT pairs the band makes inactive under S/MUX: the
    /// first two ADAT pairs at double rates, the first ADAT pair at
    /// quadruple rates, counted in input order over ADAT-typed
    /// inputs (the same ordinal law the DSP load counts use).
    /// Present playback pairs equal the present output-pair count.
    pub fn present_counts_at(&self, sample_rate: u32) -> RateBandCounts {
        let band = RateBand::from_rate_hz(sample_rate);
        let adat_pair_limit = match band {
            RateBand::Single => usize::MAX,
            RateBand::Double => 2,
            RateBand::Quad => 1,
        };
        let mut present_inputs = 0usize;
        let mut adat_ordinal = 0usize;
        for pair in self.channels.inputs.chunks(2) {
            if pair[0].channel_type == ChannelType::ADAT {
                adat_ordinal += 1;
                if adat_ordinal > adat_pair_limit {
                    continue;
                }
            }
            present_inputs += pair.len();
        }
        let present_output_pairs = self.main_display_pairs_at(sample_rate);
        RateBandCounts {
            inputs: present_inputs,
            playback_pairs: present_output_pairs,
            output_pairs: present_output_pairs,
        }
    }

    /// The profile's preamp rows with every gain maximum resolved
    /// for a reported version word.
    pub fn preamps_at(&self, version: Option<u32>) -> Vec<PreampSpec> {
        self.preamps.iter().map(|p| p.resolved(version)).collect()
    }

    /// One input's preamp row resolved for a reported version word.
    pub fn preamp_at(&self, input: usize, version: Option<u32>) -> Option<PreampSpec> {
        self.preamps
            .iter()
            .find(|p| p.input == input)
            .map(|p| p.resolved(version))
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
            talkback_receive: has_output(Operation::TalkbackReceive),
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
            // The grouped line-in reference stands on the UCX word
            // pair only (`0x0407`-`0x0707`); every other profile
            // either carries per-input lists on 3-8 or no reference
            // control there.
            line_in_ref_group58: matches!(self.id, ProfileId::UcxIf0 | ProfileId::UcxIf5),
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
            // EQ for Record, inverted, stands on register `0x10`
            // bit 6 on the Babyface types (internal types 1, 13
            // and 43) and on bit 8 on the UFX, Fireface 802, UC II
            // and UCX II (internal types 2, 8, 32 and 33); the UCX
            // word-pair profiles carry it through their options
            // word. The Babyface profiles offer that row instead
            // of the single-speed row. No other profile has a
            // decoded EQ-for-Record write, so the global alone
            // never offers the row.
            eq_for_record: matches!(
                self.id,
                ProfileId::BabyfaceClassic
                    | ProfileId::BabyfacePro
                    | ProfileId::BabyfaceProFx
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::Ufx
                    | ProfileId::Fireface802
                    | ProfileId::UcIi
                    | ProfileId::UcxIi
            ),
            // No decoded optical-out write position exists for the
            // MADIface-driver UFX products (UFX II, UFX III and
            // UFX+) in the MADIface driver or applet, so the
            // OpticalFormat global alone does not offer the row
            // there.
            optical_out: has_global(GlobalControl::OpticalFormat)
                && !matches!(
                    self.id,
                    ProfileId::UfxIi
                        | ProfileId::UfxIii
                        | ProfileId::UfxIiiUsb2
                        | ProfileId::UfxPlus
                        | ProfileId::UfxPlusUsb2
                ),
            // The Fireface 802 FS dual-optical law is per unit, not
            // per profile (register `0x1c` high word at least 200);
            // the packed backend sets this flag on a served FS unit.
            optical_out_fs: false,
            spdif_professional: has_global(GlobalControl::SpdifProfessional),
            // Bit 6 carries single-speed word clock on every profile
            // except the Babyface types, where it carries EQ for
            // Record (see `eq_for_record` above).
            word_clock_single_speed: has_global(GlobalControl::WordClock)
                && !matches!(
                    self.id,
                    ProfileId::BabyfaceClassic | ProfileId::BabyfacePro | ProfileId::BabyfaceProFx
                ),
            global_line_refs: self.global_line_refs(),
            // A decoded termination position exists on the UC/UCX
            // word-pair profiles, on UCX II / UC II (register `0x17`
            // bit 0) and on the MADIface-driver UFX products (UFX II,
            // UFX III, UFX+; register `0x10` bit 9). On UFX, Fireface
            // 802 and Babyface Pro FX bits 0-1 of register `0x17`
            // carry microphone power, so the WordClockTermination
            // global alone does not offer the row there.
            word_clock_termination: has_global(GlobalControl::WordClockTermination)
                && matches!(
                    self.id,
                    ProfileId::UcPc
                        | ProfileId::UcAp
                        | ProfileId::UcxIf0
                        | ProfileId::UcxIf5
                        | ProfileId::UcxIi
                        | ProfileId::UcIi
                        | ProfileId::UfxIi
                        | ProfileId::UfxIii
                        | ProfileId::UfxIiiUsb2
                        | ProfileId::UfxPlus
                        | ProfileId::UfxPlusUsb2
                ),
            clock_writable: self.clock_writable(),
            phones_paths: self.phones_paths,
            // The input-source selector stands on the UFX and the
            // Fireface 802 only (register `0x10` bit 9, internal
            // types 2 and 8:
            // FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 5).
            input_source: matches!(self.id, ProfileId::Ufx | ProfileId::Fireface802),
            // The word-clock output switch stands on the UCX II and
            // UC II only (register `0x17` bit 1, internal types 32
            // and 33: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC
            // sections 3 and 6).
            word_clock_output: matches!(self.id, ProfileId::UcxIi | ProfileId::UcIi),
            // The standalone-MIDI gate word `0x3d43` stands on the
            // UCX (word-pair backend) and the Fireface 802 (packed
            // product `0x0a`) only.
            standalone_midi: matches!(
                self.id,
                ProfileId::UcxIf0 | ProfileId::UcxIf5 | ProfileId::Fireface802
            ),
        }
    }

    /// Whether this profile carries the global line-in, line-out
    /// and phones reference rows. The UC profile offers them
    /// through its word-pair backend; the five packed settings-law
    /// profiles (UFX, Fireface 802, UCX II, UC II, Babyface Pro FX)
    /// offer them through register `0x17`
    /// (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6). The UCX
    /// keeps its per-group line-in reference instead.
    pub fn global_line_refs(&self) -> bool {
        matches!(
            self.id,
            ProfileId::UcPc
                | ProfileId::UcAp
                | ProfileId::Ufx
                | ProfileId::Fireface802
                | ProfileId::UcxIi
                | ProfileId::UcIi
                | ProfileId::BabyfaceProFx
        )
    }

    /// The input-source option labels in field order (field 0,
    /// field 1): `None` on every profile without the selector. The
    /// UFX selector chooses between its AES input and ADAT2; the
    /// Fireface 802 selector chooses between its XLR input and
    /// Optical 2 (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 3).
    pub fn input_source_options(&self) -> Option<&'static [&'static str]> {
        match self.id {
            ProfileId::Ufx => Some(&["AES", "ADAT2"]),
            ProfileId::Fireface802 => Some(&["XLR", "Optical 2"]),
            _ => None,
        }
    }

    /// The label for the SPDIF side of the optical-out picker. On
    /// the UFX and the Fireface 802 the SPDIF settings value is the
    /// AES/SPDIF connector format; every other profile names the
    /// plain SPDIF output (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC
    /// section 3).
    pub fn optical_spdif_label(&self) -> &'static str {
        match self.id {
            ProfileId::Ufx | ProfileId::Fireface802 => "AES/SPDIF",
            _ => "SPDIF",
        }
    }

    /// Whether the backend serving this profile can write the clock
    /// source to the unit. The word-pair UC/UCX backend and the
    /// Babyface vendor backend write the options word. The packed
    /// backend writes the clock field for the UFX, Fireface 802,
    /// UCX II, UC II and Babyface Pro FX profiles, whose EP0 law the
    /// Windows settings decode states
    /// (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5), and for the
    /// MADIface-driver profiles (MADIface XT, MADIface USB,
    /// MADIface Pro, Digiface USB, Digiface AES, Multiface III,
    /// UFX II, UFX III, UFX+, USB.MADI and RME USB.IO), whose EP0
    /// law the MADIface driver decode states in the per-device
    /// clock sections, and Digiface AVB, whose network-driver
    /// clock path the AVB protocol specification states; every
    /// other packed profile has no decoded clock write, so the
    /// picker must not offer a choice there.
    /// A new profile must classify itself here explicitly.
    pub fn clock_writable(&self) -> bool {
        matches!(
            self.id,
            ProfileId::UcPc
                | ProfileId::UcAp
                | ProfileId::UcxIf0
                | ProfileId::UcxIf5
                | ProfileId::BabyfaceClassic
                | ProfileId::BabyfacePro
                | ProfileId::Ufx
                | ProfileId::Fireface802
                | ProfileId::UcxIi
                | ProfileId::UcIi
                | ProfileId::BabyfaceProFx
                | ProfileId::MadifaceXt
                | ProfileId::MadifaceXtUsb2
                | ProfileId::MadifaceUsb
                | ProfileId::MadifacePro
                | ProfileId::DigifaceUsb
                | ProfileId::DigifaceAes
                | ProfileId::MultifaceIii
                | ProfileId::UfxIi
                | ProfileId::UfxIii
                | ProfileId::UfxIiiUsb2
                | ProfileId::UfxPlus
                | ProfileId::UfxPlusUsb2
                | ProfileId::UsbMadi
                | ProfileId::RmeUsbIo
                | ProfileId::DigifaceAvb
        )
    }
}

#[cfg(test)]
mod dsp_load_tests {
    use super::*;
    use crate::profiles::profile;

    fn counts(rev: bool, echo: bool) -> DspCounts {
        DspCounts {
            reverb_on: rev,
            echo_on: echo,
            ..Default::default()
        }
    }

    #[test]
    fn capability_mask_matches_the_host_table() {
        // Host 14005d3d0 rows, verbatim from the master.
        let m = |id: ProfileId, group: u8, ch: usize, v: Option<u32>| {
            id.capability_mask(group, ch, v)
        };
        // Input rows.
        assert_eq!(m(ProfileId::UcxIf0, 0, 0, None), 0x20038c);
        assert_eq!(m(ProfileId::UcxIf0, 0, 2, None), 0x2007d0);
        assert_eq!(m(ProfileId::UcxIf0, 0, 4, None), 0x3c0);
        assert_eq!(m(ProfileId::UcxIf0, 0, 8, None), 0x380);
        assert_eq!(m(ProfileId::UcPc, 0, 0, None), 0xc);
        assert_eq!(m(ProfileId::UcPc, 0, 2, Some(0)), 0x31);
        assert_eq!(m(ProfileId::UcPc, 0, 2, Some(5)), 0x51);
        assert_eq!(m(ProfileId::UcPc, 0, 2, None), 0x51);
        assert_eq!(m(ProfileId::UcPc, 0, 4, None), 0);
        assert_eq!(m(ProfileId::BabyfaceClassic, 0, 1, None), 0x19a);
        assert_eq!(m(ProfileId::Fireface802, 0, 8, None), 0x398);
        assert_eq!(m(ProfileId::Fireface802, 0, 12, None), 0x380);
        assert_eq!(m(ProfileId::Ufx, 0, 12, None), 0x380);
        assert_eq!(m(ProfileId::UcxIi, 0, 0, None), 0x8200388);
        assert_eq!(m(ProfileId::UcIi, 0, 2, Some(0x18)), 0x600510);
        assert_eq!(m(ProfileId::UcIi, 0, 2, Some(0x19)), 0x601110);
        // Playback rows: fxsend bit only on the listed products.
        assert_eq!(m(ProfileId::UcxIf0, 1, 0, None), 0x80);
        assert_eq!(m(ProfileId::UcPc, 1, 0, None), 0);
        assert_eq!(m(ProfileId::UcIi, 1, 0, None), 0);
        // Output rows.
        assert_eq!(m(ProfileId::Ufx, 2, 0, None), 0xe0300);
        assert_eq!(m(ProfileId::Ufx, 2, 2, None), 0xd0300);
        assert_eq!(m(ProfileId::Ufx, 2, 8, None), 0x1c0300);
        assert_eq!(m(ProfileId::Ufx, 2, 12, None), 0xc0300);
        assert_eq!(m(ProfileId::BabyfaceClassic, 2, 2, None), 0x40100);
        assert_eq!(m(ProfileId::DigifaceUsb, 2, 0, None), 0x80000);
        assert_eq!(m(ProfileId::RmeUsbIo, 2, 0, None), 0x80000);
        assert_eq!(m(ProfileId::RmeUsbIo, 0, 0, None), 0);
        // Output bit 28 is version-gated per product.
        assert_eq!(m(ProfileId::UcxIi, 2, 0, Some(0x1b)) & 0x1000_0000, 0);
        assert_eq!(m(ProfileId::UcxIi, 2, 0, Some(0x1c)) & 0x1000_0000, 0x1000_0000);
        assert_eq!(m(ProfileId::UfxIi, 2, 0, Some(0xe)) & 0x1000_0000, 0);
        assert_eq!(m(ProfileId::UfxIi, 2, 0, Some(0xf)) & 0x1000_0000, 0x1000_0000);
        assert_eq!(m(ProfileId::UfxPlus, 2, 0, Some(0x2e)) & 0x1000_0000, 0);
        assert_eq!(m(ProfileId::UfxPlus, 2, 0, Some(0x2f)) & 0x1000_0000, 0x1000_0000);
        // Guard and unknown group.
        assert_eq!(m(ProfileId::UcxIf0, 0, 0x102, None), 0);
        assert_eq!(m(ProfileId::UcxIf0, 3, 0, None), 0);
    }

    #[test]
    fn gain_max_resolution() {
        let gated = GainMax::VersionGated {
            threshold: 0x19,
            below: 12.0,
            at_or_above: 24.0,
        };
        assert_eq!(gated.resolve(Some(0x18)), 12.0);
        assert_eq!(gated.resolve(Some(0x19)), 24.0);
        assert_eq!(gated.resolve(None), 24.0);
        assert_eq!(GainMax::Fixed(65.0).resolve(Some(1)), 65.0);
    }

    #[test]
    fn ucx_present_counts_by_rate_band() {
        let ucx = profile(ProfileId::UcxIf0);
        // 18 inputs (4 ADAT pairs), 9 output pairs at single rate.
        assert_eq!(
            ucx.present_counts_at(48_000),
            RateBandCounts {
                inputs: 18,
                playback_pairs: 9,
                output_pairs: 9,
            }
        );
        // Double rate: two ADAT pairs inactive, 7 output pairs.
        assert_eq!(
            ucx.present_counts_at(96_000),
            RateBandCounts {
                inputs: 14,
                playback_pairs: 7,
                output_pairs: 7,
            }
        );
        // Quad rate: one ADAT pair active, 6 output pairs.
        assert_eq!(
            ucx.present_counts_at(192_000),
            RateBandCounts {
                inputs: 12,
                playback_pairs: 6,
                output_pairs: 6,
            }
        );
    }

    /// Every vector below is a TotalMix FX displayed-load reading
    /// taken on a Fireface UCX (firmware 49) at the stated rate.
    #[test]
    fn ucx_load_matches_totalmixfx_readings() {
        let ucx = profile(ProfileId::UcxIf0);
        let load = |c: DspCounts, rate: u32| ucx.dsp_load_percent(c, rate);

        // 44.1 kHz baselines.
        assert_eq!(load(counts(false, false), 44_100), 0);
        assert_eq!(load(counts(true, true), 44_100), 17);
        assert_eq!(load(counts(true, false), 44_100), 17);
        assert_eq!(load(counts(false, true), 44_100), 0);

        // 44.1 kHz per-pair increments over the reverb+echo baseline.
        let dyn_seq = [20, 22, 25, 28, 31, 33, 36, 39, 41];
        let eq_seq = [19, 21, 22, 24, 26, 28, 30, 32, 34];
        let lc_seq = [18, 18, 20, 20, 21, 21, 23, 23, 24];
        let al_seq = [20, 23, 25, 28, 31, 34, 37, 39, 42];
        for n in 1..=9u32 {
            let base = counts(true, true);
            assert_eq!(
                load(
                    DspCounts {
                        dynamics_pairs: n,
                        ..base
                    },
                    44_100
                ),
                dyn_seq[(n - 1) as usize],
                "dyn {n}"
            );
            assert_eq!(
                load(
                    DspCounts {
                        eq_pairs: n,
                        ..base
                    },
                    44_100
                ),
                eq_seq[(n - 1) as usize],
                "eq {n}"
            );
            assert_eq!(
                load(
                    DspCounts {
                        low_cut_pairs: n,
                        ..base
                    },
                    44_100
                ),
                lc_seq[(n - 1) as usize],
                "lc {n}"
            );
            assert_eq!(
                load(
                    DspCounts {
                        auto_level_pairs: n,
                        ..base
                    },
                    44_100
                ),
                al_seq[(n - 1) as usize],
                "al {n}"
            );
        }

        // Pair-0 combinations at 44.1 kHz.
        let one = |c: DspCounts| load(c, 44_100);
        assert_eq!(
            one(DspCounts {
                eq_pairs: 1,
                low_cut_pairs: 1,
                ..counts(true, true)
            }),
            20
        );
        assert_eq!(
            one(DspCounts {
                eq_pairs: 1,
                dynamics_pairs: 1,
                low_cut_pairs: 1,
                ..counts(true, true)
            }),
            23
        );
        assert_eq!(
            one(DspCounts {
                eq_pairs: 1,
                dynamics_pairs: 1,
                ..counts(true, true)
            }),
            21
        );

        // Echo-only and reverb-only with dynamics on all pairs.
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 9,
                    ..counts(false, true)
                },
                44_100
            ),
            24
        );
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 9,
                    ..counts(true, false)
                },
                44_100
            ),
            41
        );

        // 48 kHz shares the 44.1 kHz factors.
        assert_eq!(load(counts(true, true), 48_000), 17);
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 9,
                    ..counts(true, true)
                },
                48_000
            ),
            41
        );

        // 96 kHz: seven active input pairs (ADAT halves under
        // S/MUX); counts name the active pairs.
        assert_eq!(load(counts(true, true), 96_000), 28);
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 1,
                    ..counts(true, true)
                },
                96_000
            ),
            34
        );
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 7,
                    ..counts(true, true)
                },
                96_000
            ),
            69
        );
        assert_eq!(
            load(
                DspCounts {
                    eq_pairs: 7,
                    ..counts(true, true)
                },
                96_000
            ),
            56
        );
        assert_eq!(
            load(
                DspCounts {
                    dynamics_pairs: 7,
                    ..counts(false, false)
                },
                96_000
            ),
            41
        );

        // The displayed value clamps at 100.
        assert_eq!(
            load(
                DspCounts {
                    reverb_on: true,
                    echo_on: true,
                    dynamics_pairs: 18,
                    eq_pairs: 18,
                    auto_level_pairs: 18,
                    low_cut_pairs: 18,
                },
                44_100
            ),
            100
        );
    }

    #[test]
    fn every_profile_declares_its_startup_capture() {
        for id in ProfileId::ALL {
            let profile = profile(id);
            assert_eq!(profile.startup_capture(), id.startup_capture());
        }
        // Verified transfers: the UC reads its device-settings group;
        // the UCX-class dump carries the named request and sentinel.
        assert_eq!(
            ProfileId::UcPc.startup_capture(),
            StartupCapture::DeviceSettings
        );
        assert_eq!(
            ProfileId::UcxIf0.startup_capture(),
            StartupCapture::WordDump(WordDumpSpec {
                request: (0x3f99, 0x0812),
                completion_sentinel: 0x3d46,
                minimum_words: 1500,
                window_ticks: 69,
                decoder: DumpDecoder::UcxUfx,
            })
        );
        // Products `0x04` and `0x0a` state no word count.
        for id in [ProfileId::Ufx, ProfileId::Fireface802] {
            assert_eq!(
                id.startup_capture(),
                StartupCapture::WordDump(WordDumpSpec {
                    request: (0x3f99, 0x0812),
                    completion_sentinel: 0x3d46,
                    minimum_words: 0,
                    window_ticks: 69,
                    decoder: DumpDecoder::UcxUfx,
                }),
                "{id:?}"
            );
        }
        // The classic is verified dump-less.
        assert_eq!(
            ProfileId::BabyfaceClassic.startup_capture(),
            StartupCapture::None
        );
        // The UsbH19 class carries its decoded request and version
        // word; it states no word count (sentinel and stability decide).
        assert_eq!(
            ProfileId::UcxIi.startup_capture(),
            StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3080,
                minimum_words: 0,
                window_ticks: 169,
                decoder: DumpDecoder::UsbH19,
            })
        );
        // The UfxP class carries its decoded request and version
        // word; it states no word count (sentinel and stability decide).
        assert_eq!(
            ProfileId::UfxIi.startup_capture(),
            StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3200,
                minimum_words: 0,
                window_ticks: 179,
                decoder: DumpDecoder::UfxP,
            })
        );
        // The Hm class states its word dump on product `0x08` only;
        // the remaining Hm products and every Df product state none.
        assert_eq!(
            ProfileId::MadifaceXt.startup_capture(),
            StartupCapture::WordDump(WordDumpSpec {
                request: (0x3e04, 0x67cd),
                completion_sentinel: 0x3cb6,
                minimum_words: 0,
                window_ticks: 179,
                decoder: DumpDecoder::Hm,
            })
        );
        assert_eq!(
            ProfileId::MadifaceUsb.startup_capture(),
            StartupCapture::None
        );
        assert_eq!(
            ProfileId::DigifaceAvb.startup_capture(),
            StartupCapture::None
        );
        // Every word-dump product states within its own settings class:
        // the UcxUfx words on the UcxUfx products, the UsbH19 words
        // on the UsbH19 products, the UfxP words on the UfxP products
        // and the Hm words on product `0x08`; only the verified class
        // states a word count.
        for id in ProfileId::ALL {
            let expected = match id.tmfx_product() {
                0x04 | 0x06 | 0x0a => Some((0x3f99, 0x0812, 0x3d46)),
                0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x2b => Some((0x3e04, 0x67cd, 0x3080)),
                0x1c | 0x1f | 0x28 => Some((0x3e04, 0x67cd, 0x3200)),
                0x08 => Some((0x3e04, 0x67cd, 0x3cb6)),
                _ => None,
            };
            match id.startup_capture() {
                StartupCapture::WordDump(spec) => {
                    let (register, value, sentinel) = expected
                        .unwrap_or_else(|| panic!("{id:?} states a word dump outside its class"));
                    assert_eq!(spec.request, (register, value), "{id:?}");
                    assert_eq!(spec.completion_sentinel, sentinel, "{id:?}");
                }
                StartupCapture::None | StartupCapture::DeviceSettings => {
                    assert!(expected.is_none(), "{id:?} is in a decoded class");
                }
            }
        }
    }

    #[test]
    fn remote_forwarding_follows_the_settings_class() {
        let none = RemoteForwarding {
            din_arc: false,
            arc_usb_forwarded: false,
        };
        assert_eq!(ProfileId::UcPc.remote_forwarding(), none);
        assert_eq!(ProfileId::DigifaceDante.remote_forwarding(), none);
        assert_eq!(
            ProfileId::UcxIf0.remote_forwarding(),
            RemoteForwarding {
                din_arc: true,
                arc_usb_forwarded: false
            }
        );
        assert_eq!(
            ProfileId::Fireface802.remote_forwarding(),
            RemoteForwarding {
                din_arc: true,
                arc_usb_forwarded: true
            }
        );
        assert_eq!(
            ProfileId::UfxIi.remote_forwarding(),
            RemoteForwarding {
                din_arc: false,
                arc_usb_forwarded: true
            }
        );
        assert_eq!(
            ProfileId::UcxIi.remote_forwarding(),
            RemoteForwarding {
                din_arc: false,
                arc_usb_forwarded: true
            }
        );
        assert_eq!(
            ProfileId::MadifaceXt.remote_forwarding(),
            RemoteForwarding {
                din_arc: true,
                arc_usb_forwarded: true
            }
        );
    }

    #[test]
    fn unmeasured_profile_has_zero_load() {
        let uc = profile(ProfileId::UcPc);
        assert_eq!(
            uc.dsp_load_percent(
                DspCounts {
                    reverb_on: true,
                    echo_on: true,
                    dynamics_pairs: 9,
                    ..Default::default()
                },
                44_100
            ),
            0
        );
    }
}
