use serde::{Deserialize, Serialize};
use strum::{Display, EnumString};

/// Identifies a specific channel on an RME device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display, EnumString)]
pub enum ChannelId {
    Input(usize),
    Playback(usize),
    Output(usize),
}

/// The type of an input channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
pub enum ChannelType {
    Mic,
    Instrument,
    Line,
    SPDIF,
    ADAT,
    Madi,
    Network,
    Phones,
}

/// A single physical hardware input channel.
///
/// Each channel can be routed to every hardware output pair with
/// its own volume and pan — this is the submix (matrix) model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputChannel {
    pub id: usize,
    pub name: String,
    pub channel_type: ChannelType,
    /// Volume per output pair (0.0 – 1.0). Length = number of output pairs.
    pub volumes: Vec<f32>,
    /// Pan per output pair (-100 .. 100). Length = number of output pairs.
    pub pans: Vec<i8>,
    /// Send volume to the odd destination of each output pair.
    /// `None` at a pair means the send follows `volumes`.
    /// A split output pair carries its own odd-destination send.
    #[serde(default)]
    pub odd_volumes: Vec<Option<f32>>,
    /// Send pan to the odd destination of each output pair.
    /// `None` at a pair means the send follows `pans`.
    #[serde(default)]
    pub odd_pans: Vec<Option<i8>>,
    /// Linked-pair balance per output block (-100 .. 100), length
    /// 2 × output pairs. The balance is its own value, like TotalMix's
    /// per-source per-output pan, so it survives a fader at 0.
    #[serde(default)]
    pub balance: Vec<i8>,
    /// FX send in dB (-65..0, 0 = max). Per channel on the UCX (`NN01`).
    #[serde(default = "default_fx_send_channel_db")]
    pub fx_send_db: f32,
    pub phantom: bool, // 48V
    pub pad: bool,
    /// Hi-Z instrument input switch (Inputs 3/4 on the UC/UCX).
    #[serde(default)]
    pub instrument: bool,
    /// Runtime capability flags, filled by backends that expose the
    /// corresponding hardware switch.
    #[serde(skip)]
    pub has_pad: bool,
    #[serde(skip)]
    pub has_instrument: bool,
    #[serde(skip)]
    pub has_autoset: bool,
    pub sensitivity: Option<Sensitivity>,
    /// UCX input reference level (manual: `-10 dBV`, `+4 dBu`, `LoGain`).
    /// `None` on channels without a software Level control.
    #[serde(default)]
    pub level: Option<InputLevel>,
    /// AutoSet automatic gain reduction (UCX inputs 1/2).
    #[serde(default)]
    pub autoset: bool,
    /// Per-channel dynamics / Auto Level (UCX inputs and outputs).
    #[serde(default)]
    pub dynamics: Option<Dynamics>,
    /// Preamp gain in dB (device-specific range — see `gain_max`).
    /// `None` for channel types with no gain control
    /// (Line/SPDIF/ADAT).
    pub gain: Option<u32>,
    /// Hardware-reported maximum for `gain`, read from the ALSA
    /// control's own range at attach time. `None` alongside `gain`.
    pub gain_max: Option<u32>,
    /// Phase Ø invert flag (bitwise-NOT of the crosspoint coefficient).
    /// `#[serde(default)]` so old scene JSON still loads.
    #[serde(default)]
    pub phase: bool,
    /// Phase invert on the right side of a split input pair (`NN06 +
    /// 0x100`).  Independent of [`Self::phase`].
    #[serde(default)]
    pub phase_r: bool,
    /// Host-side "Rev Return" field `0x0003`.  The host serves and stores it
    /// on every input; it is not a preamp control.  Default -65 dB.
    #[serde(default = "default_fx_return_db")]
    pub rev_return_db: f32,
    /// Host-side talkback destination field `0x0011`.  Served on every
    /// input; default -1 (none).
    #[serde(default = "default_talkback_select_f32")]
    pub talkback_select: f32,
    /// Host-side "Chan Gain" field `0x0005` for channels with no device
    /// preamp.  The served leaf exists on all 18 inputs.
    #[serde(default)]
    pub gain_value: f32,
    /// Right-side preamp gain in raw units (`NN07 + 0x100`), used only
    /// when the pair is split.  `None` means it follows [`Self::gain`].
    #[serde(default)]
    pub gain_right: Option<u32>,
    /// Ref-level code (Instr 3/4: +4dBu / -10dBV / Boost) as the raw
    /// Ref-level code (Instr 3/4): 0 = unset, 1 = +4dBu, 2 = -10dBV,
    /// 3 = Boost.
    #[serde(default)]
    pub ref_level: u16,
    /// Hardware 3-band + low-cut DSP EQ. `Some` only for inputs whose
    /// profile gives them an EQ strip; `None` for every other input type.
    /// `#[serde(default)]` so old scene JSON without EQ still loads.
    #[serde(default)]
    pub eq: Option<InputEq>,
    pub mute: bool,
    pub solo: bool,
    /// PFL (pre-fader listen) on the input strip.
    #[serde(default)]
    pub pfl: bool,
    /// Record-enable flag stored in the Remote channel block.
    #[serde(default)]
    pub record: bool,
    /// Trim (T), dB on the master curve (-65..0, see
    /// `RmeDevice::set_trim`) — every hardware input has one (TotalMix
    /// shows a "T" button on all of them, analog and digital alike),
    /// unlike `gain` which only applies to Mic/Instrument. `set_trim`'s
    /// own trait default is a silent no-op (no register on the ALSA
    /// path), so this field is the only place a value set through it
    /// persists for the UI to read back — mirrored locally by whichever
    /// backend's `set_trim` override actually knows what to do with it,
    /// same as `gain`. `#[serde(default)]` so old scene JSON still loads.
    #[serde(default)]
    pub trim: f32,
    /// Host-side stereo width, -1..+1 (+1 = full stereo).  Applied to the
    /// pair's 2x2 send matrix when a send is written.
    #[serde(default = "default_width")]
    pub width: f32,
    /// Mid/side processing on the pair.  Inputs also carry `NN05`; the
    /// send matrix is rewritten with the M/S encoder.
    #[serde(default)]
    pub ms_proc: bool,
    /// DURec play-channel assignment (descriptor field `0x10`):
    /// the recorded-file track this strip plays in DURec Record
    /// View. Stored raw as seeded from a packed-class dump.
    /// Code 0 is Off. Code n selects channel n, or the pair
    /// n/n+1 in the pair family.
    #[serde(default)]
    pub play_channel: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
pub enum Sensitivity {
    Minus10dBV,
    Plus4dBu,
}

impl Sensitivity {
    /// Every sensitivity value, in picker order.
    pub const ALL: [Sensitivity; 2] = [Sensitivity::Minus10dBV, Sensitivity::Plus4dBu];

    pub fn label(self) -> &'static str {
        match self {
            Sensitivity::Minus10dBV => "-10dBV",
            Sensitivity::Plus4dBu => "+4dBu",
        }
    }
}

/// Reference-level presets of a Fireface input.
///
/// The UCX manual gives three values for inputs 3/4 and 5–8: `-10 dBV`,
/// `+4 dBu` and `LoGain`.  The wire values are measured for inputs 3/4
/// (`NN08`: 1 = +4 dBu, 2 = LoGain, 0 = −10 dBV inferred).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
pub enum InputLevel {
    Minus10dBV,
    Plus4dBu,
    LoGain,
}

impl InputLevel {
    /// Every input reference level, in picker order.
    pub const ALL: [InputLevel; 3] = [
        InputLevel::Minus10dBV,
        InputLevel::Plus4dBu,
        InputLevel::LoGain,
    ];

    /// Raw `NN08` code.  `-10 dBV` = 0 is inferred from the three-value enum.
    pub fn code(self) -> u16 {
        match self {
            InputLevel::Minus10dBV => 0,
            InputLevel::Plus4dBu => 1,
            InputLevel::LoGain => 2,
        }
    }

    pub fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => InputLevel::Minus10dBV,
            1 => InputLevel::Plus4dBu,
            2 => InputLevel::LoGain,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            InputLevel::Minus10dBV => "-10dBV",
            InputLevel::Plus4dBu => "+4dBu",
            InputLevel::LoGain => "LoGain",
        }
    }
}

/// Reference-level presets of a Fireface output pair.
///
/// The UCX output reference registers carry three values: `-10 dBV`,
/// `+4 dBu` and `Hi Gain`. Code 2 is Hi Gain here, where an input's
/// code 2 is LoGain, so the output picker must not reuse `InputLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
pub enum OutputLevel {
    Minus10dBV,
    Plus4dBu,
    HiGain,
}

impl OutputLevel {
    /// Every output reference level, in picker order.
    pub const ALL: [OutputLevel; 3] = [
        OutputLevel::Minus10dBV,
        OutputLevel::Plus4dBu,
        OutputLevel::HiGain,
    ];

    /// Raw code. `0` = −10 dBV, `1` = +4 dBu, `2` = Hi Gain.
    pub fn code(self) -> u16 {
        match self {
            OutputLevel::Minus10dBV => 0,
            OutputLevel::Plus4dBu => 1,
            OutputLevel::HiGain => 2,
        }
    }

    pub fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => OutputLevel::Minus10dBV,
            1 => OutputLevel::Plus4dBu,
            2 => OutputLevel::HiGain,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            OutputLevel::Minus10dBV => "-10dBV",
            OutputLevel::Plus4dBu => "+4dBu",
            OutputLevel::HiGain => "HiGain",
        }
    }
}

/// Per-channel Compressor / Expander / Auto Level state (UCX manual §25.3.3).
///
/// Values use the UI units; the device encoding is 0.1 dB / ×10 / raw ms and
/// is applied in the Fireface backend.  `on` is the shared Dynamics button;
/// `auto_level` is the independent Auto Level button.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dynamics {
    pub on: bool,
    /// CompEx gain, −30..+30 dB.
    pub gain_db: f32,
    /// CompEx attack, 0..200 ms.
    pub attack_ms: u16,
    /// CompEx release, 100..999 ms.
    pub release_ms: u16,
    /// Compressor threshold, −60..0 dB.
    pub comp_threshold_db: f32,
    /// Compressor ratio, 1..10.
    pub comp_ratio: f32,
    /// Expander threshold, −99..−20 dB.
    pub exp_threshold_db: f32,
    /// Expander ratio, 1..10.
    pub exp_ratio: f32,
    pub auto_level: bool,
    /// Auto Level max gain, 0..18 dB.
    pub auto_max_gain_db: f32,
    /// Auto Level headroom, 3..12 dB.
    pub auto_headroom_db: f32,
    /// Auto Level rise time, 0.1..9.9 s.
    pub auto_rise_s: f32,
}

impl Default for Dynamics {
    fn default() -> Self {
        Self {
            on: false,
            gain_db: 0.0,
            attack_ms: 10,
            release_ms: 300,
            comp_threshold_db: -30.0,
            comp_ratio: 1.0,
            exp_threshold_db: -60.0,
            exp_ratio: 1.0,
            auto_level: false,
            auto_max_gain_db: 6.0,
            auto_headroom_db: 6.0,
            auto_rise_s: 5.0,
        }
    }
}

impl Dynamics {
    pub fn clamped(mut self) -> Self {
        self.gain_db = self.gain_db.clamp(-30.0, 30.0);
        self.attack_ms = self.attack_ms.min(200);
        self.release_ms = self.release_ms.clamp(100, 999);
        self.comp_threshold_db = self.comp_threshold_db.clamp(-60.0, 0.0);
        self.comp_ratio = self.comp_ratio.clamp(1.0, 10.0);
        self.exp_threshold_db = self.exp_threshold_db.clamp(-99.0, -20.0);
        self.exp_ratio = self.exp_ratio.clamp(1.0, 10.0);
        self.auto_max_gain_db = self.auto_max_gain_db.clamp(0.0, 18.0);
        self.auto_headroom_db = self.auto_headroom_db.clamp(3.0, 12.0);
        self.auto_rise_s = self.auto_rise_s.clamp(0.1, 9.9);
        self
    }
}

/// Global Reverb settings (UCX manual §25.6).  Registers `0x3c00..0x3c0d`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Reverb {
    pub on: bool,
    /// Algorithm, model-leaf index 0..14 (block-3 property `0x2d`).
    /// Leaf 4 is Envelope, 5 is Gated, 6 is Space/Classic. The device
    /// register `0x3c01` uses the UI/wire ordering instead; the
    /// permutation lives in `presets::algorithm_leaf_to_wire`.
    pub kind: u8,
    /// Per-algorithm remembered room scale, indexed by leaf algorithm.
    /// Selecting an algorithm restores its remembered value; writing
    /// room scale updates the current algorithm's entry.
    #[serde(default = "default_room_scale_by_kind")]
    pub room_scale_by_kind: [f32; 15],
    /// Per-algorithm remembered high cut in Hz, indexed by leaf
    /// algorithm. Same law as `room_scale_by_kind`.
    #[serde(default = "default_high_cut_by_kind")]
    pub high_cut_by_kind: [f32; 15],
    /// 0..999 ms.
    pub pre_delay_ms: u16,
    /// 20..500 Hz.
    pub low_cut_hz: u16,
    /// 0.5..3.0; 0.01 units.
    pub room_scale: f32,
    /// 2000..20000 Hz.
    pub high_cut_hz: u16,
    /// 0..100.
    pub smoothness: u8,
    /// Signed dB, 0.1 dB units on the wire.
    pub volume_db: f32,
    /// 0..100: 0 mono, 100 full stereo; 0.01 units on the wire
    /// (block-3 property 0..1, device register `0x3c0d`).
    pub width: f32,
    /// Envelope only: attack, 5..400 ms (`0x3c05`).
    #[serde(default = "default_attack_ms")]
    pub attack_ms: u16,
    /// Envelope and Gated: hold, 5..400 ms (`0x3c06`).
    #[serde(default = "default_hold_ms")]
    pub hold_ms: u16,
    /// Envelope and Gated: release, 5..500 ms (`0x3c07`).
    #[serde(default = "default_release_ms")]
    pub release_ms: u16,
    /// Space only: reverb time in 0.1 s units (`0x3c09`).
    #[serde(default = "default_reverb_time_ds")]
    pub reverb_time_ds: u16,
    /// Space only: high damp in Hz (`0x3c0a`).
    #[serde(default = "default_high_damp_hz")]
    pub high_damp_hz: u16,
}

/// A channel whose send was never set is closed (-65 dB), not at unity.
pub fn default_fx_send_channel_db() -> f32 {
    -65.0
}

/// Stereo width centre: +1.0 is full stereo, the no-op value.
fn default_width() -> f32 {
    1.0
}

/// The captured output reference-level code.
fn default_output_ref_level() -> u8 {
    1
}

fn default_strip_level() -> f32 {
    1.0
}

/// Initial per-algorithm room scale, by leaf algorithm index,
/// current-generation variant. Seeded by the host model; selecting
/// an algorithm before any room scale write restores these values.
pub const ROOM_SCALE_BY_KIND_INIT: [f32; 15] = [
    1.5, 2.0, 2.0, 1.5, 2.0, 1.5, 1.7, 2.0, 2.0, 1.0, 1.0, 2.0, 2.0, 1.5, 2.0,
];

/// Initial per-algorithm room scale, by leaf algorithm index,
/// legacy-generation variant. A unit speaking the legacy
/// seven-name reverb generation seeds this table instead.
pub const ROOM_SCALE_BY_KIND_INIT_LEGACY: [f32; 15] = [
    1.5, 2.5, 3.0, 1.5, 2.0, 1.5, 1.7, 3.0, 2.0, 1.0, 1.0, 3.0, 3.0, 1.5, 2.0,
];

/// Initial per-algorithm high cut in Hz, by leaf algorithm index.
pub const HIGH_CUT_BY_KIND_INIT: [f32; 15] = [
    8000.0, 8000.0, 6000.0, 10000.0, 10000.0, 8000.0, 12000.0, 12000.0, 16000.0, 18000.0,
    18000.0, 18000.0, 10000.0, 14000.0, 12000.0,
];

fn default_room_scale_by_kind() -> [f32; 15] {
    ROOM_SCALE_BY_KIND_INIT
}

fn default_high_cut_by_kind() -> [f32; 15] {
    HIGH_CUT_BY_KIND_INIT
}

fn default_attack_ms() -> u16 {
    20
}
fn default_hold_ms() -> u16 {
    40
}
fn default_release_ms() -> u16 {
    100
}
fn default_reverb_time_ds() -> u16 {
    20
}
fn default_high_damp_hz() -> u16 {
    12_000
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            on: false,
            kind: 0,
            room_scale_by_kind: ROOM_SCALE_BY_KIND_INIT,
            high_cut_by_kind: HIGH_CUT_BY_KIND_INIT,
            pre_delay_ms: 22,
            low_cut_hz: 49,
            room_scale: 1.5,
            high_cut_hz: 11_900,
            smoothness: 93,
            volume_db: -15.8,
            width: 52.0,
            attack_ms: default_attack_ms(),
            hold_ms: default_hold_ms(),
            release_ms: default_release_ms(),
            reverb_time_ds: default_reverb_time_ds(),
            high_damp_hz: default_high_damp_hz(),
        }
    }
}

/// Global Echo settings.  Registers `0x3c20..0x3c26`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Echo {
    pub on: bool,
    /// 0 = Stereo Echo, 1 = Stereo Cross (confirmed), 2 = Pong Echo
    /// (0/2 inferred from the manual's order).
    pub kind: u8,
    /// 0.01 s units on the wire.
    pub delay_ms: u16,
    /// 0..100 %.
    pub feedback: u8,
    /// Echo high-cut selection: 0 Off, 1 16 kHz, 2 12 kHz, 3 8 kHz,
    /// 4 4 kHz, 5 2 kHz (`0x3c24`).
    pub high_cut: u8,
    /// Signed dB, 0.1 dB units on the wire.
    pub volume_db: f32,
    /// 0..100: 0 mono, 100 full stereo; 0.01 units on the wire
    /// (block-3 property 0..1, device register `0x3c26`).
    pub width: f32,
}

impl Default for Echo {
    fn default() -> Self {
        Self {
            on: false,
            kind: 1,
            delay_ms: 600,
            feedback: 20,
            high_cut: 0,
            volume_db: -10.0,
            width: 100.0,
        }
    }
}

fn default_fx_return_db() -> f32 {
    -65.0
}

/// One EQ band's type. The UCX-family device type registers carry
/// Bell and Shelf on band 1 (`NN41`), Bell, Shelf and Low Pass on
/// band 3 (`NN48`), and fix band 2 to Bell (no type register).
/// `Off` is not a device type: it is the host model's alias for a
/// Bell band at 0 dB, kept so scenes written with it still load; no
/// selector offers it and no per-band setter accepts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, Default)]
pub enum EqBandType {
    #[default]
    Off,
    Bell,
    LowShelf,
    HighShelf,
    /// Band 3 only: low-pass (the manual's Hi Cut). Device value 2.
    LowPass,
}

impl EqBandType {
    /// The types the band's device register can carry, in register
    /// order — the one list behind every EQ type selector and every
    /// per-band type setter, on every backend that has EQ. Band 2
    /// has no type register and is fixed Bell.
    pub fn for_band(band: usize) -> &'static [EqBandType] {
        match band {
            0 => &[EqBandType::Bell, EqBandType::LowShelf],
            1 => &[EqBandType::Bell],
            _ => &[EqBandType::Bell, EqBandType::HighShelf, EqBandType::LowPass],
        }
    }
}

/// One of the 3 parametric bands in an [`InputEq`] strip.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub band_type: EqBandType,
    /// 20 – 20000 Hz.
    pub freq_hz: u16,
    /// Q factor, 0.05 – 10.0 (ALSA raw is Q x 100).
    pub q: f32,
    /// -24.0 – +24.0 dB (ALSA raw is dB x 10).
    pub gain_db: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            band_type: EqBandType::Off,
            freq_hz: 1000,
            q: 0.7,
            gain_db: 0.0,
        }
    }
}

/// Hardware 3-band parametric EQ + low cut on one analog input strip
/// (`eq.c`: 3 bands, a shared enable, and a low-cut filter).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InputEq {
    pub enabled: bool,
    pub bands: [EqBand; 3],
    /// 20 – 20000 Hz.
    pub low_cut_freq_hz: u16,
    /// 6, 12, 18, or 24 dB/octave.
    pub low_cut_slope_db_oct: u8,
    /// Low cut is independent of the main EQ bypass (`enabled`), as on
    /// RME's hardware.  Old scenes predate this field and load as off.
    #[serde(default)]
    pub low_cut_enabled: bool,
}

impl Default for InputEq {
    fn default() -> Self {
        Self {
            enabled: false,
            // Match the hardware/TotalMix starting positions (bass,
            // mid, treble).  The bands are Off, but these frequencies
            // are what the red/green/blue response segments divide on.
            bands: [
                EqBand {
                    freq_hz: 80,
                    ..EqBand::default()
                },
                EqBand::default(),
                EqBand {
                    freq_hz: 5_000,
                    ..EqBand::default()
                },
            ],
            low_cut_freq_hz: 20,
            low_cut_slope_db_oct: 6,
            low_cut_enabled: false,
        }
    }
}

impl InputEq {
    /// The host descriptor defaults the model is built with.
    ///
    /// These are the values the reference writes on construction and at a
    /// field-pass reset, so a channel that never received a served value
    /// carries them.  They differ from [`InputEq::default`], which is the
    /// generic starting point for a strip the host has not described.
    pub fn factory() -> Self {
        Self {
            enabled: false,
            bands: [
                EqBand {
                    band_type: EqBandType::LowShelf,
                    freq_hz: 80,
                    q: 1.0,
                    gain_db: 0.0,
                },
                EqBand {
                    band_type: EqBandType::Bell,
                    freq_hz: 1_000,
                    q: 1.0,
                    gain_db: 0.0,
                },
                EqBand {
                    band_type: EqBandType::HighShelf,
                    freq_hz: 5_000,
                    q: 1.0,
                    gain_db: 0.0,
                },
            ],
            low_cut_freq_hz: 20,
            low_cut_slope_db_oct: 12,
            low_cut_enabled: false,
        }
    }
}

/// One RoomEQ band on a hardware output strip (the packed-class
/// output-DSP block, fields `0x35`..`0x54`).
///
/// Only bands 1, 8 and 9 carry a type field; the other bands
/// carry no type code. A band with no seeded value keeps the
/// zero defaults.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RoomEqBand {
    /// Band gain in dB.
    pub gain_db: f32,
    /// Band frequency in Hz.
    pub freq_hz: u16,
    /// Band Q factor.
    pub q: f32,
    /// Band type code as stored by fields `0x52`..`0x54`.
    /// Codes run 0..3 and are band-relative: band 1 is
    /// 0 Bell, 1 Shelf, 2 High Pass, 3 Low Pass; bands 8 and 9
    /// are 0 Bell, 1 Shelf, 2 Low Pass, 3 High Pass.
    #[serde(default)]
    pub type_code: Option<i32>,
}

impl Default for RoomEqBand {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            freq_hz: 0,
            q: 0.0,
            type_code: None,
        }
    }
}

/// The output RoomEQ: a nine-band EQ with one enable.
///
/// Field meanings: FIREFFACE-UFX-II-PROTOCOL-SPEC section 5
/// (the output-DSP block) and the vendor parameter-name table
/// (parameter slots: enable and band 1..9 gain/frequency/Q,
/// with type fields on bands 1, 8 and 9 only).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RoomEq {
    pub enabled: bool,
    pub bands: [RoomEqBand; 9],
}

impl Default for RoomEq {
    fn default() -> Self {
        Self {
            enabled: false,
            bands: [RoomEqBand::default(); 9],
        }
    }
}

/// A single software playback channel (from the computer to the device).
///
/// Same submix model: one volume + pan per hardware output pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackChannel {
    pub id: usize,
    pub name: String,
    /// Volume per output pair (0.0 – 1.0).
    pub volumes: Vec<f32>,
    /// Pan per output pair (-100 .. 100).
    pub pans: Vec<i8>,
    /// Send volume to the odd destination of each output pair.
    /// `None` at a pair means the send follows `volumes`.
    /// A split output pair carries its own odd-destination send.
    #[serde(default)]
    pub odd_volumes: Vec<Option<f32>>,
    /// Send pan to the odd destination of each output pair.
    /// `None` at a pair means the send follows `pans`.
    #[serde(default)]
    pub odd_pans: Vec<Option<i8>>,
    /// Linked-pair balance per output block (-100 .. 100), length
    /// 2 × output pairs, kept when the pair volume is 0.
    #[serde(default)]
    pub balance: Vec<i8>,
    /// FX send in dB (-65..0, 0 = max). Per channel on the UCX (`0x47A0`
    /// family, linear on the wire).
    #[serde(default = "default_fx_send_channel_db")]
    pub fx_send_db: f32,
    /// Stereo-split flag: the strip's L/R crosspoints are rewritten to
    /// 0x2000/0x0000 (split mono) instead of 0x1000/0x1000 (-6 dB pair).
    #[serde(default)]
    pub split: bool,
    /// Trim (T) in dB, 0 to -65: a negative value attenuates every send
    /// of this channel (see `RmeDevice::set_trim`).
    #[serde(default)]
    pub trim: f32,
    /// Host-side stereo width, -1..+1 (+1 = full stereo).  Applied to the
    /// pair's 2x2 send matrix when a send is written.
    #[serde(default = "default_width")]
    pub width: f32,
    /// Mid/side processing on the pair; the send matrix is rewritten with
    /// the M/S encoder.  Playback has no register, only the matrix.
    #[serde(default)]
    pub ms_proc: bool,
    /// Host-side "Rev Return" field `0x0003`.  Served and stored on every
    /// playback; default -65 dB.
    #[serde(default = "default_fx_return_db")]
    pub rev_return_db: f32,
    /// Host-side "Chan Gain" field `0x0005`.  Served and stored on every
    /// playback; default 0.
    #[serde(default)]
    pub gain_value: f32,
    /// Phase invert on the playback strip.
    #[serde(default)]
    pub phase: bool,
    /// PFL (pre-fader listen) on the playback strip.
    #[serde(default)]
    pub pfl: bool,
    /// Record-enable flag stored in the Remote channel block.
    #[serde(default)]
    pub record: bool,
    /// Talkback channel selected for this playback strip.  `-1` = none.
    #[serde(default = "default_talkback_select")]
    pub talkback_select: i8,
    pub mute: bool,
    pub solo: bool,
}

fn default_talkback_select() -> i8 {
    -1
}

fn default_talkback_select_f32() -> f32 {
    -1.0
}

/// A physical hardware output (stereo pair) on the device.
///
/// Each output has a master volume, mute, and solo — the "bottom row"
/// in TotalMix. Inputs and playbacks route INTO these outputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputChannel {
    pub id: usize,
    pub name: String,
    /// Master volume for this output as linear gain.  1.0 = 0 dB;
    /// 2.0 = +6 dB is valid on hardware outputs.
    pub volume: f32,
    /// Reference level code stored in the Remote output block.
    #[serde(default = "default_output_ref_level")]
    pub ref_level: u8,
    /// Chan Level strip leaf (Remote property 0x0004) as a raw linear
    /// value.  On the UC this leaf is stored per channel with fractional
    /// values and is independent of the fader column; grouped reference
    /// writes mirror their code here as well.
    #[serde(default = "default_strip_level")]
    pub strip_level: f32,
    /// M/S processing flag stored in the Remote output block.
    #[serde(default)]
    pub ms_proc: bool,
    /// Stereo width, `-1..+1`, stored in the Remote output block.
    #[serde(default = "default_width")]
    pub width: f32,
    /// PFL flag stored in the Remote output block.
    #[serde(default)]
    pub pfl: bool,
    /// Record-enable flag stored in the Remote output block.
    #[serde(default)]
    pub record: bool,
    /// Per-output EQ/low cut on hardware whose DSP runs on outputs too
    /// (UCX: every hardware output).  `None` means the output has no EQ.
    #[serde(default)]
    pub eq: Option<InputEq>,
    /// Per-output RoomEQ (the packed-class output-DSP block).
    /// `None` means the output carries no RoomEQ block.
    #[serde(default)]
    pub roomeq: Option<RoomEq>,
    /// Loopback flag (the input signal is fed back into the playback
    /// path) — bReq 0x15, one mono channel per side (AN1/2 = ch 0/1).
    #[serde(default)]
    pub loopback: bool,
    /// Per-output dynamics / Auto Level (UCX hardware outputs only).
    #[serde(default)]
    pub dynamics: Option<Dynamics>,
    /// UCX output balance, signed −100..+100 (`0xNN01`).  Independent of
    /// the pair's volume.
    #[serde(default)]
    pub balance: i8,
    /// UCX per-output FX Return, 0.1 dB signed (`0xNN03`).
    #[serde(default = "default_fx_return_db")]
    pub fx_return_db: f32,
    /// Output phase, one side each (`base + 0x07`, `base + 0x107`).
    #[serde(default)]
    pub phase_l: bool,
    #[serde(default)]
    pub phase_r: bool,
    /// Excludes this output from Trim Gain changes.  Host-side: the trim
    /// factor is 1 for sends into a No-Trim destination.
    #[serde(default)]
    pub no_trim: bool,
    /// This output receives the Talkback source while Talkback is active.
    /// Host-side monitoring flag; it writes no register by itself.
    #[serde(default)]
    pub talkback: bool,
    /// Talkback source selected for this output strip. `-1` = none.
    #[serde(default = "default_talkback_select")]
    pub talkback_select: i8,
    /// Host-side "Chan Gain" field `0x0005` on the output strip.  The
    /// output strip carries the leaf; default 0. On a RoomEQ output
    /// the same slot is the RoomEQ volume calibration in dB
    /// (-24..+3 dB in 0.1 dB steps).
    #[serde(default)]
    pub gain_value: f32,
    pub mute: bool,
    pub solo: bool,
    /// CUE engaged — this output's own dedicated playback pair (`PB
    /// {pair+1}`) is exclusively monitored through the AN1/2 bus, every
    /// other playback pair muted there. See [`RmeDevice::set_cue`].
    /// Exclusive across every output (only one can be cued at a time,
    /// same as solo); the monitor state is part of the saved scene.
    #[serde(default)]
    pub cue: bool,
    /// DURec play-channel assignment (descriptor field `0x10`):
    /// the recorded-file track this strip plays in DURec Record
    /// View. Stored raw as seeded from a packed-class dump.
    /// Code 0 is Off. Code n selects channel n, or the pair
    /// n/n+1 in the pair family.
    #[serde(default)]
    pub play_channel: i32,
    /// Crossfeed code (descriptor field `0x34`, output tails),
    /// stored raw as seeded. Code 0 is Off. Codes 1..5 are the
    /// five crossfeed strengths.
    #[serde(default)]
    pub crossfeed: i32,
    /// Output delay in milliseconds (output-DSP field `0x36`),
    /// seeded from a packed-class dump. Wire units are 0.01 ms.
    /// The selector range is 0..42.5 ms in 0.01 ms steps.
    #[serde(default)]
    pub delay_ms: f32,
}

impl InputChannel {
    pub fn new(id: usize, name: &str, channel_type: ChannelType, outputs: usize) -> Self {
        Self {
            id,
            name: name.to_string(),
            channel_type,
            // No send into any output until the user routes the channel.
            // A routing exists while its level is above -inf, so a 1.0 here
            // would be a real 0 dB route into every bus (GUI spec 8.1.1).
            volumes: vec![0.0; outputs],
            pans: vec![0; outputs],
            odd_volumes: Vec::new(),
            odd_pans: Vec::new(),
            balance: vec![0; outputs * 2],
            fx_send_db: default_fx_send_channel_db(),
            phantom: false,
            pad: false,
            instrument: false,
            has_pad: false,
            has_instrument: false,
            has_autoset: false,
            sensitivity: None,
            level: None,
            autoset: false,
            dynamics: None,
            gain: None,
            gain_max: None,
            phase: false,
            phase_r: false,
            rev_return_db: default_fx_return_db(),
            talkback_select: default_talkback_select_f32(),
            gain_value: 0.0,
            gain_right: None,
            ref_level: 0,
            eq: None,
            mute: false,
            solo: false,
            pfl: false,
            record: false,
            trim: 0.0,
            width: 1.0,
            ms_proc: false,
            play_channel: 0,
        }
    }

    /// The send volume to one destination of an output pair.
    /// The odd destination uses its own slot when one is stored
    /// and otherwise follows `volumes`.
    pub fn send_volume(&self, pair: usize, odd_destination: bool) -> Option<f32> {
        if odd_destination {
            if let Some(Some(volume)) = self.odd_volumes.get(pair) {
                return Some(*volume);
            }
        }
        self.volumes.get(pair).copied()
    }

    /// The send pan to one destination of an output pair.
    /// The odd destination uses its own slot when one is stored
    /// and otherwise follows `pans`.
    pub fn send_pan(&self, pair: usize, odd_destination: bool) -> Option<i8> {
        if odd_destination {
            if let Some(Some(pan)) = self.odd_pans.get(pair) {
                return Some(*pan);
            }
        }
        self.pans.get(pair).copied()
    }

    /// Store the send volume to the odd destination of a pair.
    /// `None` returns the pair to following `volumes`.
    pub fn set_odd_volume(&mut self, pair: usize, volume: Option<f32>) {
        if pair >= self.odd_volumes.len() {
            self.odd_volumes.resize(pair + 1, None);
        }
        self.odd_volumes[pair] = volume;
    }

    /// Store the send pan to the odd destination of a pair.
    /// `None` returns the pair to following `pans`.
    pub fn set_odd_pan(&mut self, pair: usize, pan: Option<i8>) {
        if pair >= self.odd_pans.len() {
            self.odd_pans.resize(pair + 1, None);
        }
        self.odd_pans[pair] = pan;
    }

    /// Return both odd-destination slots of a pair to following
    /// the per-pair slots. A pair with no stored slot stays so.
    pub fn clear_odd_send(&mut self, pair: usize) {
        if pair < self.odd_volumes.len() {
            self.odd_volumes[pair] = None;
        }
        if pair < self.odd_pans.len() {
            self.odd_pans[pair] = None;
        }
    }
}

impl PlaybackChannel {
    pub fn new(id: usize, name: &str, outputs: usize) -> Self {
        Self {
            id,
            name: name.to_string(),
            // The straight-playback route is set by `build_playbacks`; every
            // other bus starts unrouted.
            volumes: vec![0.0; outputs],
            pans: vec![0; outputs],
            odd_volumes: Vec::new(),
            odd_pans: Vec::new(),
            balance: vec![0; outputs * 2],
            fx_send_db: default_fx_send_channel_db(),
            split: false,
            trim: 0.0,
            width: 1.0,
            ms_proc: false,
            phase: false,
            pfl: false,
            record: false,
            rev_return_db: default_fx_return_db(),
            gain_value: 0.0,
            talkback_select: default_talkback_select(),
            mute: false,
            solo: false,
        }
    }

    /// The send volume to one destination of an output pair.
    /// The odd destination uses its own slot when one is stored
    /// and otherwise follows `volumes`.
    pub fn send_volume(&self, pair: usize, odd_destination: bool) -> Option<f32> {
        if odd_destination {
            if let Some(Some(volume)) = self.odd_volumes.get(pair) {
                return Some(*volume);
            }
        }
        self.volumes.get(pair).copied()
    }

    /// The send pan to one destination of an output pair.
    /// The odd destination uses its own slot when one is stored
    /// and otherwise follows `pans`.
    pub fn send_pan(&self, pair: usize, odd_destination: bool) -> Option<i8> {
        if odd_destination {
            if let Some(Some(pan)) = self.odd_pans.get(pair) {
                return Some(*pan);
            }
        }
        self.pans.get(pair).copied()
    }

    /// Store the send volume to the odd destination of a pair.
    /// `None` returns the pair to following `volumes`.
    pub fn set_odd_volume(&mut self, pair: usize, volume: Option<f32>) {
        if pair >= self.odd_volumes.len() {
            self.odd_volumes.resize(pair + 1, None);
        }
        self.odd_volumes[pair] = volume;
    }

    /// Store the send pan to the odd destination of a pair.
    /// `None` returns the pair to following `pans`.
    pub fn set_odd_pan(&mut self, pair: usize, pan: Option<i8>) {
        if pair >= self.odd_pans.len() {
            self.odd_pans.resize(pair + 1, None);
        }
        self.odd_pans[pair] = pan;
    }

    /// Return both odd-destination slots of a pair to following
    /// the per-pair slots. A pair with no stored slot stays so.
    pub fn clear_odd_send(&mut self, pair: usize) {
        if pair < self.odd_volumes.len() {
            self.odd_volumes[pair] = None;
        }
        if pair < self.odd_pans.len() {
            self.odd_pans[pair] = None;
        }
    }
}

impl OutputChannel {
    pub fn new(id: usize, name: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            volume: 1.0,
            ref_level: default_output_ref_level(),
            strip_level: default_strip_level(),
            ms_proc: false,
            width: default_width(),
            pfl: false,
            record: false,
            eq: None,
            roomeq: None,
            loopback: false,
            dynamics: None,
            balance: 0,
            fx_return_db: default_fx_return_db(),
            phase_l: false,
            phase_r: false,
            no_trim: false,
            talkback: false,
            talkback_select: default_talkback_select(),
            gain_value: 0.0,
            mute: false,
            solo: false,
            cue: false,
            play_channel: 0,
            crossfeed: 0,
            delay_ms: 0.0,
        }
    }
}
