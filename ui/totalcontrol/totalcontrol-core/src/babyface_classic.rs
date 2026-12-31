//! The Babyface-classic and the Babyface Pro through the kernel hwdep
//! transport (the shared UcBf backend).
//!
//! Neither unit has state readback for its mixer, so the host owns the mix:
//! the channel model (faders, pans, mutes, solos, output masters) is kept in
//! memory and every change is realised as the set of `0x12` crosspoint and
//! output-master writes that differ from what was last sent.  The register
//! maps are in `docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md` and
//! `docs/spec/BABYFACE-PRO-PROTOCOL-SPEC.md`; the per-product parameters
//! (stride, counts, gain laws, switch word, meter layout) live in
//! [`Variant`].
//!
//! - crosspoint: `addr = stride * out + src`; `src` 0..inputs-1 are the
//!   hardware inputs, then the software playback channels;
//! - output master: `addr = 0x3e0 + out`;
//! - value: an 18-bit linear level (`0x8000` = 0 dB), sent as
//!   `wValue = level >> 2`, `wIndex = (level & 3) << 14 | addr`;
//! - mic gain: `0x1a`, `wIndex` = input;
//! - Hi-Z instrument switch: classic input 1 only, `0x17` bit 5; the
//!   Pro has no decoded instrument write position (its switch-word
//!   bits 2/3 carry the reference level of inputs 2/3);
//! - +48 V: `0x17`, `wValue` = bits, `wIndex` = mask; bit 0 = Mic 1,
//!   bit 1 = Mic 2 (the Pro writes one combined switch word, see
//!   [`Variant::Pro`]);
//! - clock source: `0x10` options word, bits 0..3 (`wIndex` mask
//!   `0x000f`); encoded field Internal 1, Optical In 4 (the Windows
//!   applet names for this device). Legacy stored names resolve:
//!   SPDIF In is field 2, ADAT In is the optical input. Request
//!   `0x1c` is the firmware-revision IN read, not a clock write.
//! - settings fields: the same options word carries Optical Out
//!   (bit 10, set for SPDIF output), Output Format (bit 7, set for
//!   Professional) and EQ for Record on bit 6 inverted (bit set =
//!   EQ for Record off). Each setter sends its one bit under its
//!   own update mask and adopts the value only on a confirmed
//!   send, exactly as the clock write does.
//!
//! Nothing is written at open.  The first full write (matrix, masters, mic
//! gain and +48 V) happens when the saved scene is applied, or at
//! `begin_metering` when there is none, so the unit never passes through a
//! default mix.  Controls the backend does not drive return an error.
//!
//! Meters come from the DSP read-back on IF1 bulk IN `0x85`, which the
//! driver delivers as `EV_METER` events.  A classic packet is 456 bytes:
//! 38 little-endian `u64` mean-square values, then 38 `u32` peak values.
//! Slot order is inputs 0..9, playback 0..13, outputs 0..13 (the last two
//! outputs are the FX send bus).  A Pro packet is 480 bytes with the same
//! shape at 40 slots (12 inputs, 14 playback, 14 outputs).  Peak full
//! scale is `2^27`, power full scale `2^55`, and 31 marks a channel below
//! range.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::capabilities::DeviceCapabilities;
use crate::channel::{
    ChannelId, ChannelType, Dynamics, Echo, EqBandType, InputChannel, InputEq, InputLevel,
    OutputChannel, PlaybackChannel, Reverb, Sensitivity,
};
use crate::device::{DeviceSettings, MeterReading, RmeDevice};
use crate::error::Error;
use crate::fireface::abi::{is_babyface_classic, is_babyface_pro, EV_METER};
use crate::fireface::control_worker::{AsyncWriter, ControlSink};
use crate::fireface::hwdep::{Direction, Hwdep};
use crate::mock::MockDevice;
use crate::profile::DeviceProfile;
use crate::profiles::babyface_classic::PROFILE as CLASSIC_PROFILE;
use crate::profiles::babyface_pro::PROFILE as PRO_PROFILE;
use crate::scene::Scene;

/// One UcBf product the shared backend serves.  Every per-product
/// parameter of the backend is a function of this value; the write
/// laws themselves are shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Babyface-classic (USB product `0x3fc7`, TMFX product `0x05`).
    Classic,
    /// Babyface Pro (USB product `0x3fc0`, TMFX product `0x1b`).
    Pro,
}

impl Variant {
    /// The `HwdepInfo` product id selecting this variant.
    fn matches_product(self, product: u32) -> bool {
        match self {
            Variant::Classic => is_babyface_classic(product),
            Variant::Pro => is_babyface_pro(product),
        }
    }

    /// The canonical model name of this variant.
    fn model(self) -> &'static str {
        match self {
            Variant::Classic => "Babyface-classic",
            Variant::Pro => "Babyface Pro",
        }
    }

    /// The device profile of this variant.
    fn profile(self) -> &'static DeviceProfile {
        match self {
            Variant::Classic => &CLASSIC_PROFILE,
            Variant::Pro => &PRO_PROFILE,
        }
    }

    /// The profile id of this variant.
    fn profile_id(self) -> crate::profile::ProfileId {
        match self {
            Variant::Classic => crate::profile::ProfileId::BabyfaceClassic,
            Variant::Pro => crate::profile::ProfileId::BabyfacePro,
        }
    }

    /// Crosspoint stride: wire addresses step by this per output.
    fn stride(self) -> u16 {
        match self {
            Variant::Classic => STRIDE,
            Variant::Pro => 26,
        }
    }

    /// Hardware-input count; also the matrix playback source base.
    fn inputs(self) -> usize {
        match self {
            Variant::Classic => INPUTS,
            Variant::Pro => 12,
        }
    }

    /// Hardware gain inputs driven through `0x1a`.
    fn gain_inputs(self) -> usize {
        match self {
            Variant::Classic => 2,
            Variant::Pro => 4,
        }
    }

    /// Meter slots in one `0x85` packet.
    fn meter_slots(self) -> usize {
        match self {
            Variant::Classic => METER_SLOTS,
            Variant::Pro => 40,
        }
    }

    /// Meter slot of playback channel 0.
    fn meter_playback_base(self) -> usize {
        match self {
            Variant::Classic => METER_PLAYBACK_BASE,
            Variant::Pro => 12,
        }
    }

    /// Meter slot of output channel 0.
    fn meter_output_base(self) -> usize {
        match self {
            Variant::Classic => METER_OUTPUT_BASE,
            Variant::Pro => 26,
        }
    }
}
const REQ_MIXER: u8 = 0x12;
/// Options/rate-family word. The clock source is bits 0..3 here.
const REQ_OPTIONS: u8 = 0x10;
/// Optical-out field of the options word: bit 10, set for SPDIF
/// output. Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
const OPTICAL_OUT_MASK: u16 = 0x0400;
/// SPDIF-professional field of the options word: bit 7 (Output
/// Format). Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
const SPDIF_PROFESSIONAL_MASK: u16 = 0x0080;
/// Bit 6 of the options word. On the Babyface types it carries EQ
/// for Record inverted (bit set = EQ for Record off), not
/// single-speed word clock. Laws:
/// FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
const SINGLE_SPEED_MASK: u16 = 0x0040;
/// Clock-source field mask of the options word: bits 0..3.
const CLOCK_FIELD_MASK: u16 = 0x000f;
/// Loopback flag-map request (Pro only): `wIndex` = channel 0..29,
/// `wValue` 1/0. Every toggle writes the full 30-channel map.
const REQ_LOOPBACK: u8 = 0x15;
const LOOPBACK_CHANNELS: usize = 30;
const REQ_PGA: u8 = 0x1a;
/// DDS word request for the pitch/varispeed clock quad.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 4.
const REQ_DDS: u8 = 0x1b;
/// Settings register: `wValue` = new bits, `wIndex` = mask.
const REQ_SETTINGS: u8 = 0x17;
/// +48 V on Mic 1 / Mic 2: bits 0 / 1 of the settings register.
const PHANTOM_BIT: [u16; 2] = [0x0001, 0x0002];
/// Hi-Z instrument switch on input 2 only: bit 5 of the settings register.
const INSTRUMENT_BIT: u16 = 0x0020;
const INSTRUMENT_INPUT: usize = 1;
const STRIDE: u16 = 24;
const MASTER_BASE: u16 = 0x3e0;
const OUTPUTS: usize = 12;
const INPUTS: usize = 10;
const UNITY: f32 = 32768.0;
/// Mic gain: raw 0 = 0 dB; raw 1..18 = `6 + 3 * raw` dB (9..60 dB).
/// The lowest grid value is 0 dB.
const MIC_GAIN_MIN_DB: u32 = 0;
const MIC_GAIN_MAX_DB: u32 = 60;
const MIC_GAIN_STEP_DB: u32 = 3;
/// Pro mic gain (inputs 0/1): 0..65 dB in 1 dB steps.  The model gain
/// unit is the dB value itself.
const PRO_MIC_GAIN_MAX_DB: u32 = 65;
/// Pro instrument gain (inputs 2/3): 0..9 dB in 0.5 dB steps.  The model
/// gain unit is the half-dB count, which is also the wire code
/// (`trunc(2 * dB)` in the reference flush).
const PRO_INST_GAIN_MAX: u32 = 18;
/// Pro switch-flush follow-up request (no data stage), sent after every
/// `0x17` switch word for the Pro.
const REQ_FOLLOWUP: u8 = 0x21;
/// Reference-level codes of Pro inputs 2/3: 0 = −10 dBV, 1 = +4 dBu,
/// 2 = Boost.
const PRO_REF_MINUS10: u16 = 0;
const PRO_REF_PLUS4: u16 = 1;
const PRO_REF_BOOST: u16 = 2;
/// The reference-level picker list of Pro inputs 2/3, in selector
/// order: raw code per entry.
pub(crate) const PRO_REF_OPTIONS: [(&'static str, u16); 3] = [
    ("-10dBV", PRO_REF_MINUS10),
    ("+4dBu", PRO_REF_PLUS4),
    ("Boost", PRO_REF_BOOST),
];

/// The four `(wValue, wIndex)` DDS sends of one pitch value: one
/// word per base family (32, 44.1, 48 and 50 kHz), the family index
/// in the low bits of `wIndex`, the pitch clamped to ±5 %.
fn pitch_dds_sends(pitch_percent: f32) -> [(u16, u16); 4] {
    let pitch = pitch_percent.clamp(-5.0, 5.0);
    let mut sends = [(0u16, 0u16); 4];
    for (family, base) in [32_000u32, 44_100, 48_000, 50_000]
        .iter()
        .enumerate()
    {
        let dds = (0x5f5e10000000u64 as f64 / (*base as f64 * (1.0 + pitch as f64 / 100.0)))
            .round() as u64;
        sends[family] = (
            (dds >> 16) as u16,
            ((dds & 0xff00) as u16) | family as u16,
        );
    }
    sends
}

/// Pack a Pro mic-gain value (0..65 dB) into the `0x1a` `wValue` for
/// inputs 0/1: the driver flush remaps `v < 63` to
/// `(v % 3) << 5 | v / 3` and `v >= 63` to `(v - 60) << 5 | 20`.
fn pro_mic_gain_packed(db: u32) -> u16 {
    let v = db.min(PRO_MIC_GAIN_MAX_DB);
    let (q, r) = if v < 63 {
        (v / 3, v % 3)
    } else {
        (20, v - 60)
    };
    ((r << 5) | q) as u16
}
/// How often the stream rate is re-read from the driver.
const RATE_POLL: Duration = Duration::from_millis(500);

fn unsupported(model: &str, what: &str) -> Error {
    Error::InvalidChannel(format!("{what} is not supported on the {model}"))
}

/// Linear pan law shared with the Fireface UC backend.
fn pan_split(volume: f32, pan: i8) -> (f32, f32) {
    let v = volume.clamp(0.0, 2.0);
    let p = pan.clamp(-100, 100) as f32 / 100.0;
    let l = v * if p > 0.0 { 1.0 - p } else { 1.0 };
    let r = v * if p < 0.0 { 1.0 + p } else { 1.0 };
    (l, r)
}

/// Host-side channel trim (0..-65 dB) as a linear factor, the same law
/// as the Fireface UCX backend's `trim_gain`.
fn trim_factor(db: f32) -> f32 {
    10f32.powf(db.clamp(-65.0, 0.0) / 20.0)
}

/// Linear gain -> 18-bit level.
fn level18(gain: f32) -> u32 {
    (gain.clamp(0.0, 2.0) * UNITY).round() as u32
}

const fn crosspoint_address(out: u16, src: u16) -> u16 {
    out * STRIDE + src
}

const fn master_address(out: u16) -> u16 {
    MASTER_BASE + out
}

/// Pack an 18-bit level into the `0x12` `wValue`/`wIndex` pair.
fn mixer_word(level: u32) -> (u16, u16) {
    ((level >> 2) as u16, ((level & 3) << 14) as u16)
}

/// Encoded clock-source field (bits 0..3 of the `0x10` options
/// word) for a profile clock-source name, under mask `0x000f`:
/// Internal 1, Optical In 4. Laws:
/// FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
fn clock_field(source: &str) -> Result<u16, Error> {
    match source {
        "Internal" => Ok(1),
        "Optical In" => Ok(4),
        // Legacy stored-setting names. The Windows applet offers
        // only Optical In and Internal for this device. Kept so
        // older stored settings resolve: SPDIF In is SyncRef 1
        // (field 2), ADAT In is the optical input (field 4).
        "SPDIF In" => Ok(2),
        "ADAT In" => Ok(4),
        _ => Err(Error::InvalidChannel(format!(
            "clock source {source} is not supported"
        ))),
    }
}

fn mic_gain_raw(db: u32) -> u16 {
    let db = db.min(MIC_GAIN_MAX_DB);
    if db <= 4 {
        0
    } else {
        (1 + db.saturating_sub(8) / MIC_GAIN_STEP_DB) as u16
    }
}

/// The gain the unit actually applies for a requested value.
fn mic_gain_snap(db: u32) -> u32 {
    let raw = mic_gain_raw(db) as u32;
    if raw == 0 {
        MIC_GAIN_MIN_DB
    } else {
        6 + MIC_GAIN_STEP_DB * raw
    }
}

const OUT_NAMES: [&str; 12] = [
    "AN1", "AN2", "PH3", "PH4", "AS1", "AS2", "ADAT3", "ADAT4", "ADAT5", "ADAT6", "ADAT7", "ADAT8",
];

/// Human-readable form of one `0x12` write, for debug logging.
fn describe(variant: Variant, addr: u16, level: u32) -> String {
    let db = if level == 0 {
        "-inf".to_string()
    } else {
        format!("{:+.1} dB", 20.0 * (level as f32 / UNITY).log10())
    };
    if addr >= MASTER_BASE {
        let out = (addr - MASTER_BASE) as usize;
        return format!("master {} = {db}", OUT_NAMES.get(out).unwrap_or(&"?"));
    }
    let stride = variant.stride();
    let out = (addr / stride) as usize;
    let src = addr % stride;
    let base = variant.inputs() as u16;
    let src = if src < base {
        format!("in{}", src + 1)
    } else {
        format!("pb{}", src - base + 1)
    };
    format!("{src} -> {} = {db}", OUT_NAMES.get(out).unwrap_or(&"?"))
}

/// Shares the Babyface hwdep handle with the control-I/O worker, so
/// worker writes and backend reads stay serialized on one handle.
struct HwdepSink(Arc<Mutex<Hwdep>>);

impl ControlSink for HwdepSink {
    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, crate::error::Error> {
        self.0
            .lock()
            .unwrap()
            .vendor(request, direction, value, index, data)
            .map_err(crate::error::Error::Io)
    }

    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), crate::error::Error> {
        self.0
            .lock()
            .unwrap()
            .write_words(words)
            .map_err(crate::error::Error::Io)
    }
}

/// The Babyface-classic or Babyface Pro (vendor mode) over
/// `snd-fireface-uc`.
pub struct BabyfaceClassic {
    /// Which UcBf product this handle serves.
    variant: Variant,
    state: MockDevice,
    hw: Arc<Mutex<Hwdep>>,
    /// Kernel card index this handle was opened on.
    card: i32,
    /// Shared control-I/O worker (H4); vendor writes queue here.
    worker: Option<Arc<AsyncWriter>>,
    firmware: Option<u32>,
    /// Register `0x1c` hardware-revision word, read once at open.
    hw_revision: Option<u32>,
    serial: Option<String>,
    /// Last level sent per `0x12` address.
    sent: RefCell<HashMap<u16, u32>>,
    /// Last raw mic gain sent per gain input.
    sent_gain: RefCell<Vec<Option<u16>>>,
    /// Last +48 V state sent per input (Pro: folded into the switch word).
    sent_phantom: RefCell<Vec<Option<bool>>>,
    /// Last pad state sent per mic input (Pro only).
    sent_pad: RefCell<Vec<Option<bool>>>,
    /// Last Hi-Z instrument state sent for input 2 (classic only).
    sent_instrument: RefCell<Option<bool>>,
    /// Last combined switch word and follow-up value sent (Pro only).
    sent_switch: RefCell<Option<(u16, u16)>>,
    /// Set by the first scene apply or `begin_metering`; nothing is
    /// written before that.
    armed: Cell<bool>,
    last_rate_poll: Cell<Option<Instant>>,
    /// Peaks from the DSP meter packets, held until read.
    meters: RefCell<DspMeters>,
    /// Last register `0x11` status word read and when, for the
    /// digital-input sync report.
    sync_cache: RefCell<Option<(Instant, Option<u32>)>>,
}

/// Meter slots in one `0x85` packet.
const METER_SLOTS: usize = 38;
const METER_PACKET: usize = METER_SLOTS * 12;
const METER_PLAYBACK_BASE: usize = 10;
const METER_OUTPUT_BASE: usize = 24;
const METER_PLAYBACKS: usize = 14;
/// Peak full scale (`2^27`).
const METER_FULL_SCALE: f32 = 134_217_728.0;
/// Power full scale (`2^55`).
const METER_POWER_FULL_SCALE: f32 = 36_028_797_018_963_968.0;
/// Raw values at or below this mark a channel below range.
const METER_BELOW_RANGE: u64 = 31;

/// Peak and RMS per meter slot since the last read, as fractions of full
/// scale.  Peaks are held at the maximum since the last read; the RMS
/// level is the latest packet's value.
struct DspMeters {
    held: Vec<Option<f32>>,
    power: Vec<Option<f32>>,
    last_packet: Option<Instant>,
}

impl Default for DspMeters {
    fn default() -> Self {
        Self::new(METER_SLOTS)
    }
}

impl DspMeters {
    fn new(slots: usize) -> Self {
        Self {
            held: vec![None; slots],
            power: vec![None; slots],
            last_packet: None,
        }
    }

    fn apply(&mut self, data: &[u8]) {
        let slots = self.held.len();
        if data.len() < slots * 12 {
            return;
        }
        let powers = &data[..slots * 8];
        for (slot, word) in self.power.iter_mut().zip(powers.chunks_exact(8)) {
            let raw = u64::from_le_bytes(word.try_into().unwrap());
            let level = if raw <= METER_BELOW_RANGE {
                0.0
            } else {
                (raw as f32 / METER_POWER_FULL_SCALE).sqrt().min(1.0)
            };
            *slot = Some(level);
        }
        let peaks = &data[slots * 8..slots * 12];
        for (slot, word) in self.held.iter_mut().zip(peaks.chunks_exact(4)) {
            let raw = u32::from_le_bytes(word.try_into().unwrap());
            let level = if raw as u64 <= METER_BELOW_RANGE {
                0.0
            } else {
                (raw as f32 / METER_FULL_SCALE).min(1.0)
            };
            *slot = Some(slot.map_or(level, |held| held.max(level)));
        }
        self.last_packet = Some(Instant::now());
    }

    /// Takes the held peaks of `count` slots starting at `base`.
    fn take(&mut self, base: usize, count: usize) -> Vec<f32> {
        let slots = self.held.len();
        if base >= slots {
            return vec![0.0; count];
        }
        let end = (base + count).min(slots);
        let mut out: Vec<f32> = self.held[base..end]
            .iter_mut()
            .map(|slot| slot.take().unwrap_or(0.0))
            .collect();
        out.resize(count, 0.0);
        out
    }

    /// Takes (RMS, peak, over) readings of `count` slots starting at
    /// `base`.  The packet carries no over flag.
    fn take_readings(&mut self, base: usize, count: usize) -> Vec<(f32, f32, bool)> {
        (0..count)
            .map(|i| {
                let idx = base + i;
                if idx < self.held.len() {
                    (
                        self.power[idx].take().unwrap_or(0.0),
                        self.held[idx].take().unwrap_or(0.0),
                        false,
                    )
                } else {
                    (0.0, 0.0, false)
                }
            })
            .collect()
    }
}

impl BabyfaceClassic {
    /// Whether the kernel driver exposes a consumer of `variant` now.
    fn present_variant(variant: Variant) -> bool {
        (0..32).any(|card| {
            Hwdep::open(card)
                .and_then(|hw| hw.info())
                .is_ok_and(|i| variant.matches_product(i.product))
        })
    }

    /// Whether the kernel driver exposes a Babyface-classic right now.
    pub fn present() -> bool {
        Self::present_variant(Variant::Classic)
    }

    /// Whether the kernel driver exposes a Babyface Pro right now.
    pub fn present_pro() -> bool {
        Self::present_variant(Variant::Pro)
    }

    /// Open the first consumer of `variant` the kernel driver exposes,
    /// optionally by serial.
    fn open_variant(variant: Variant, serial: Option<&str>) -> Result<Self, Error> {
        let wanted = serial.filter(|serial| !serial.is_empty());
        for card in 0..32 {
            let Ok(hw) = Hwdep::open(card) else {
                continue;
            };
            let Ok(info) = hw.info() else {
                continue;
            };
            if !variant.matches_product(info.product) {
                continue;
            }
            if wanted.is_some_and(|wanted| info.serial_str() != wanted) {
                continue;
            }
            return Self::with_hwdep(hw, variant);
        }
        Err(Error::DeviceNotFound {
            model: variant.model().into(),
        })
    }

    /// Open the first Babyface-classic the kernel driver exposes.
    pub fn open_first() -> Result<Self, Error> {
        Self::open_identity(None)
    }

    /// Open the Babyface-classic with `serial`, or the first one when
    /// `serial` is `None` or empty.
    pub fn open_identity(serial: Option<&str>) -> Result<Self, Error> {
        Self::open_variant(Variant::Classic, serial)
    }

    /// Open the first Babyface Pro the kernel driver exposes.
    pub fn open_first_pro() -> Result<Self, Error> {
        Self::open_identity_pro(None)
    }

    /// Open the Babyface Pro with `serial`, or the first one when
    /// `serial` is `None` or empty.
    pub fn open_identity_pro(serial: Option<&str>) -> Result<Self, Error> {
        Self::open_variant(Variant::Pro, serial)
    }

    /// Every consumer of `variant` the kernel driver exposes, as
    /// `(card, serial)` pairs.
    fn discover_variant(variant: Variant) -> Vec<(i32, String)> {
        let mut found = Vec::new();
        for card in 0..32 {
            let Ok(hw) = Hwdep::open(card) else {
                continue;
            };
            if let Ok(info) = hw.info() {
                if variant.matches_product(info.product) {
                    found.push((card, info.serial_str()));
                }
            }
        }
        found
    }

    /// Every Babyface-classic the kernel driver exposes, as
    /// `(card, serial)` pairs.
    pub fn discover() -> Vec<(i32, String)> {
        Self::discover_variant(Variant::Classic)
    }

    /// Every Babyface Pro the kernel driver exposes, as
    /// `(card, serial)` pairs.
    pub fn discover_pro() -> Vec<(i32, String)> {
        Self::discover_variant(Variant::Pro)
    }

    /// The UcBf product this handle serves.
    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// Kernel card index of the opened handle.
    pub fn card(&self) -> i32 {
        self.card
    }

    /// Firmware revision reported by the driver, when available.
    pub fn firmware(&self) -> Option<u32> {
        self.firmware
    }

    /// Hardware-revision word (register `0x1c`), when the unit answered.
    pub fn hardware_revision(&self) -> Option<u32> {
        self.hw_revision
    }

    /// Unit serial reported by the driver, when available.
    pub fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn with_hwdep(hw: Hwdep, variant: Variant) -> Result<Self, Error> {
        let info = hw.info().ok();
        let card = info.as_ref().map_or(-1, |info| info.card as i32);
        let firmware = info
            .as_ref()
            .and_then(|info| (info.firmware > 0).then_some(info.firmware));
        let serial = info.as_ref().and_then(|info| {
            let serial = info.serial_str();
            (!serial.is_empty()).then_some(serial)
        });
        let mut state = MockDevice::open_with(variant.profile())?;
        for (idx, ch) in state.inputs_mut().iter_mut().enumerate() {
            ch.phantom = false;
            ch.pad = false;
            ch.has_instrument = match variant {
                Variant::Classic => idx == INSTRUMENT_INPUT,
                Variant::Pro => false,
            };
            ch.instrument = false;
            ch.eq = None;
            ch.sensitivity = None;
            ch.volumes.iter_mut().for_each(|v| *v = 0.0);
            ch.pans.iter_mut().for_each(|p| *p = 0);
            // Gain law per product: the classic mic grid (0 dB, then a
            // 3 dB grid to 60 dB); the Pro clamps to its preamp ranges
            // (ch 0/1 in 1 dB steps to 65, ch 2/3 in half-dB units to
            // 18, already set by the profile preamps in the mock).
            match variant {
                Variant::Classic => {
                    if ch.channel_type == ChannelType::Mic {
                        ch.gain_max = Some(MIC_GAIN_MAX_DB);
                        ch.gain = Some(MIC_GAIN_MIN_DB);
                    } else {
                        ch.gain_max = None;
                        ch.gain = None;
                    }
                }
                Variant::Pro => {
                    if idx >= variant.gain_inputs() {
                        ch.gain_max = None;
                        ch.gain = None;
                    } else if ch.gain.is_some() {
                        ch.gain = Some(0);
                    }
                    ch.phantom = false;
                    ch.pad = false;
                }
            }
        }
        // Playback pair n -> output pair n at 0 dB, as TotalMix sets it up.
        for pb in state.playbacks_mut() {
            let pair = pb.id / 2;
            for (out, v) in pb.volumes.iter_mut().enumerate() {
                *v = if out == pair { 1.0 } else { 0.0 };
            }
            pb.pans.iter_mut().for_each(|p| *p = 0);
        }
        for out in state.outputs_mut() {
            out.volume = 1.0;
        }
        let hw_revision = hw
            .vendor(
                crate::fireface::protocol::req::REVISION,
                Direction::In,
                0,
                0,
                &[0u8; 4],
            )
            .ok()
            .and_then(|d| crate::device::decode_revision_word(&d));
        let hw = Arc::new(Mutex::new(hw));
        let worker = AsyncWriter::new(Arc::new(Mutex::new(Box::new(HwdepSink(Arc::clone(&hw))))))
            .map(Arc::new);
        let gain_inputs = variant.gain_inputs();
        let mut dev = Self {
            variant,
            state,
            meters: RefCell::new(DspMeters::new(variant.meter_slots())),
            hw,
            card,
            worker,
            firmware,
            hw_revision,
            serial,
            sent: RefCell::new(HashMap::new()),
            sent_gain: RefCell::new(vec![None; gain_inputs]),
            sent_phantom: RefCell::new(vec![None; 2]),
            sent_pad: RefCell::new(vec![None; 2]),
            sent_instrument: RefCell::new(None),
            sent_switch: RefCell::new(None),
            armed: Cell::new(false),
            last_rate_poll: Cell::new(None),
            sync_cache: RefCell::new(None),
        };
        dev.refresh_rate();
        Ok(dev)
    }

    /// The register `0x11` status word, cached for one second: the
    /// digital-input lock/sync/rate fields change slowly, and the
    /// shared hwdep handle stays serialized with the control
    /// worker either way.
    fn status_word(&self) -> Option<u32> {
        const STATUS_TTL: Duration = Duration::from_millis(1000);
        if let Some((at, word)) = *self.sync_cache.borrow() {
            if at.elapsed() < STATUS_TTL {
                return word;
            }
        }
        let word = self
            .hw
            .lock()
            .ok()?
            .vendor(
                crate::fireface::protocol::req::STATUS,
                Direction::In,
                0,
                0,
                &[0u8; 4],
            )
            .ok()
            .filter(|d| d.len() >= 4)
            .map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        *self.sync_cache.borrow_mut() = Some((Instant::now(), word));
        word
    }

    /// Decode the digital-input sync report of this backend: the
    /// settings dialog of its types carries one digital-input row,
    /// the optical input on lock bit 1.
    fn decode_input_sync(word: u32) -> Vec<crate::device::InputSyncState> {
        crate::device::decode_status_inputs(word, &[(crate::device::SyncInput::Optical, 1)])
    }

    /// The stream rate follows the host; show what the driver runs at.
    fn refresh_rate(&mut self) {
        self.last_rate_poll.set(Some(Instant::now()));
        if let Ok(info) = self.hw.lock().unwrap().info() {
            if info.rate > 0 {
                self.state.settings_mut().sample_rate = info.rate;
            }
        }
    }

    /// Snap the stored mic gains onto the unit's 3 dB grid.  Edits that
    /// arrive through the `*_mut` accessors bypass `set_gain`, so
    /// `poll_events` runs this before its sync.
    fn snap_mic_gains(&mut self) {
        match self.variant {
            Variant::Classic => {
                for ch in self.state.inputs_mut() {
                    ch.gain = ch.gain.map(mic_gain_snap);
                }
            }
            Variant::Pro => {
                for (idx, ch) in self.state.inputs_mut().iter_mut().enumerate() {
                    let max = match idx {
                        0 | 1 => PRO_MIC_GAIN_MAX_DB,
                        2 | 3 => PRO_INST_GAIN_MAX,
                        _ => continue,
                    };
                    ch.gain = ch.gain.map(|g| g.min(max));
                }
            }
        }
    }

    /// Allow device writes and send the whole model.
    fn arm(&self) {
        self.armed.set(true);
        self.sync();
    }

    /// Fail closed when a saved scene cannot be applied: no sends and no
    /// output level, so nothing reaches the outputs through a default mix.
    fn silence_model(&mut self) {
        for ch in self.state.inputs_mut() {
            ch.volumes.iter_mut().for_each(|v| *v = 0.0);
            ch.phantom = false;
            ch.instrument = false;
            ch.solo = false;
            ch.mute = false;
            if ch.gain.is_some() {
                ch.gain = Some(MIC_GAIN_MIN_DB);
            }
        }
        for ch in self.state.playbacks_mut() {
            ch.volumes.iter_mut().for_each(|v| *v = 0.0);
            ch.solo = false;
            ch.mute = false;
        }
        for out in self.state.outputs_mut() {
            out.volume = 0.0;
            out.solo = false;
            out.mute = false;
        }
    }

    fn vendor_out(&self, request: u8, value: u16, index: u16) -> std::io::Result<()> {
        if let Some(worker) = &self.worker {
            return worker
                .send_vendor(request, Direction::Out, value, index, &[])
                .map_err(|e| std::io::Error::other(format!("{e:?}")));
        }
        self.hw
            .lock()
            .unwrap()
            .vendor(request, Direction::Out, value, index, &[])
            .map(|_| ())
    }

    /// Send one field-scoped options-word value: `wValue` carries
    /// the field bit when `on` is set, `wIndex` is the field mask
    /// alone, so no other options bit changes.
    fn send_options_field(&self, on: bool, mask: u16) -> Result<(), Error> {
        let value = if on { mask } else { 0 };
        self.vendor_out(REQ_OPTIONS, value, mask)?;
        Ok(())
    }

    /// The composed options word (mask `0x05cf`) for the fields this
    /// backend owns: the encoded clock source, bit 6 = EQ for Record
    /// inverted, bit 7 = SPDIF professional, bit 10 = optical out
    /// SPDIF. Sent after a pitch quad: the quad latches on the next
    /// settings-word write.
    fn options_word(&self) -> u16 {
        let s = self.state.settings();
        let mut word = clock_field(&s.clock_source).unwrap_or(1);
        if !s.eq_for_record {
            word |= SINGLE_SPEED_MASK;
        }
        if s.spdif_professional {
            word |= SPDIF_PROFESSIONAL_MASK;
        }
        if s.optical_out_spdif {
            word |= OPTICAL_OUT_MASK;
        }
        word
    }

    /// Write the full 30-channel loopback map: the named channels at
    /// `on`, every other channel 0. The map is always written whole.
    fn write_loopback_map(&self, channels: &[usize], on: bool) -> Result<(), Error> {
        for ch in 0..LOOPBACK_CHANNELS {
            let value = if on && channels.contains(&ch) { 1 } else { 0 };
            self.vendor_out(REQ_LOOPBACK, value, ch as u16)?;
        }
        Ok(())
    }

    /// The level every `0x12` address should hold for the current model.
    fn desired(&self) -> Vec<(u16, u32)> {
        let st = &self.state;
        let inputs = st.inputs();
        let playbacks = st.playbacks();
        let outputs = st.outputs();
        let solo = inputs.iter().any(|c| c.solo) || playbacks.iter().any(|c| c.solo);
        let stride = self.variant.stride();
        let playback_base = self.variant.inputs() as u16;
        let sources = stride as usize;
        let mut cells = Vec::with_capacity(OUTPUTS * sources + OUTPUTS);

        for out in 0..OUTPUTS {
            let pair = out / 2;
            let side = out % 2;
            for (i, ch) in inputs.iter().enumerate() {
                let audible = !ch.mute && (!solo || ch.solo);
                let vol = ch.volumes.get(pair).copied().unwrap_or(0.0) * trim_factor(ch.trim);
                let pan = ch.pans.get(pair).copied().unwrap_or(0);
                let gain = if !audible {
                    0.0
                } else if ch.channel_type == ChannelType::Mic {
                    let (l, r) = pan_split(vol, pan);
                    if side == 0 {
                        l
                    } else {
                        r
                    }
                } else if i % 2 == side {
                    // Optical inputs are stereo pairs: each side feeds its
                    // own output side, the pan acts as balance.
                    let base_pan = inputs[i & !1].pans.get(pair).copied().unwrap_or(0);
                    let (l, r) = pan_split(vol, base_pan);
                    if side == 0 {
                        l
                    } else {
                        r
                    }
                } else {
                    0.0
                };
                cells.push(((out as u16) * stride + i as u16, level18(gain)));
            }
            for ch in playbacks {
                let audible = !ch.mute && (!solo || ch.solo);
                let vol = ch.volumes.get(pair).copied().unwrap_or(0.0) * trim_factor(ch.trim);
                let pan = ch.pans.get(pair).copied().unwrap_or(0);
                let (l, r) = pan_split(vol, pan);
                // A playback channel feeds its own side of each pair; the
                // pan acts as balance, as on the Fireface UC.
                let gain = if !audible || ch.id % 2 != side {
                    0.0
                } else if side == 0 {
                    l
                } else {
                    r
                };
                let src = playback_base + ch.id as u16;
                cells.push(((out as u16) * stride + src, level18(gain)));
            }
            let master = outputs
                .get(out)
                .map(|o| if o.mute { 0.0 } else { o.volume })
                .unwrap_or(0.0);
            cells.push((master_address(out as u16), level18(master)));
        }
        cells
    }

    /// Send every crosspoint, master, preamp gain and +48 V that changed.
    fn sync(&self) {
        if !self.armed.get() {
            return;
        }
        let mut sent = self.sent.borrow_mut();
        let mut matrix_failed = false;
        for (addr, level) in self.desired() {
            if sent.get(&addr) == Some(&level) {
                continue;
            }
            let (value, index) = mixer_word(level);
            let index = index | addr;
            log::debug!("{}", describe(self.variant, addr, level));
            match self.vendor_out(REQ_MIXER, value, index) {
                Ok(()) => {
                    sent.insert(addr, level);
                }
                Err(e) => {
                    // Retried on the next sync.  A failed matrix write
                    // stops this sync here: the preamp writes below do
                    // not run over a partially written mix.
                    log::warn!("{}: 0x12 {addr:#05x} failed: {e}", self.variant.model());
                    matrix_failed = true;
                    break;
                }
            }
        }
        drop(sent);
        if matrix_failed {
            log::warn!("{}: skipping preamp writes until the matrix write succeeds", self.variant.model());
            return;
        }

        let model = self.variant.model();
        let mut sent_gain = self.sent_gain.borrow_mut();
        for (idx, ch) in self.state.inputs().iter().take(self.variant.gain_inputs()).enumerate() {
            let Some(db) = ch.gain else { continue };
            let raw: u16 = match self.variant {
                Variant::Classic => mic_gain_raw(db),
                Variant::Pro => {
                    if idx < 2 {
                        pro_mic_gain_packed(db)
                    } else {
                        db.min(PRO_INST_GAIN_MAX) as u16
                    }
                }
            };
            if sent_gain[idx] == Some(raw) {
                continue;
            }
            match self.vendor_out(REQ_PGA, raw, idx as u16) {
                Ok(()) => sent_gain[idx] = Some(raw),
                Err(e) => log::warn!("{model}: mic gain {idx} failed: {e}"),
            }
        }
        drop(sent_gain);

        match self.variant {
            Variant::Classic => self.sync_classic_switches(),
            Variant::Pro => self.sync_pro_switch(),
        }
    }

    /// Classic `0x17` settings writes: one masked write per switch.
    fn sync_classic_switches(&self) {
        let mut sent_phantom = self.sent_phantom.borrow_mut();
        for (idx, ch) in self.state.inputs().iter().take(2).enumerate() {
            if sent_phantom[idx] == Some(ch.phantom) {
                continue;
            }
            let bit = PHANTOM_BIT[idx];
            match self.vendor_out(REQ_SETTINGS, if ch.phantom { bit } else { 0 }, bit) {
                Ok(()) => {
                    log::info!(
                        "Babyface-classic: 48V on Mic {} {}",
                        idx + 1,
                        if ch.phantom { "on" } else { "off" }
                    );
                    sent_phantom[idx] = Some(ch.phantom);
                }
                Err(e) => log::warn!("Babyface-classic: 48V {idx} failed: {e}"),
            }
        }
        drop(sent_phantom);

        let mut sent_instrument = self.sent_instrument.borrow_mut();
        if let Some(ch) = self.state.inputs().get(INSTRUMENT_INPUT) {
            if *sent_instrument != Some(ch.instrument) {
                let on = ch.instrument;
                match self.vendor_out(
                    REQ_SETTINGS,
                    if on { INSTRUMENT_BIT } else { 0 },
                    INSTRUMENT_BIT,
                ) {
                    Ok(()) => {
                        log::info!(
                            "Babyface-classic: Hi-Z instrument on input 2 {}",
                            if on { "on" } else { "off" }
                        );
                        *sent_instrument = Some(on);
                    }
                    Err(e) => log::warn!("Babyface-classic: Hi-Z failed: {e}"),
                }
            }
        }
    }

    /// The Pro combined `0x17` switch word (mask `0x3f`): bit 0/1 =
    /// phantom ch0/1, bit 4/5 = pad ch0/1. Bits 2/3 are the
    /// reference-level bits of inputs 2/3: set selects +4 dBu.
    /// Laws: BABYFACE-PRO-PROTOCOL-SPEC section 6.
    fn pro_switch_word(&self) -> u16 {
        let inputs = self.state.inputs();
        let phantom = |idx: usize| inputs.get(idx).is_some_and(|ch| ch.phantom);
        let pad = |idx: usize| inputs.get(idx).is_some_and(|ch| ch.pad);
        let ref_is_plus4 = |idx: usize| {
            inputs.get(idx).is_some_and(|ch| ch.ref_level == PRO_REF_PLUS4)
        };
        let mut word: u16 = 0;
        if phantom(0) { word |= 0x0001; }
        if phantom(1) { word |= 0x0002; }
        if ref_is_plus4(2) { word |= 0x0004; }
        if ref_is_plus4(3) { word |= 0x0008; }
        if pad(0) { word |= 0x0010; }
        if pad(1) { word |= 0x0020; }
        word
    }

    /// The `0x21` follow-up value: bit 0/1 set when inputs 2/3 stand
    /// at Boost (reference code 2). A cleared switch bit with its
    /// follow-up bit set selects Boost; both clear selects −10 dBV.
    fn pro_followup_word(&self) -> u16 {
        let inputs = self.state.inputs();
        let is_boost = |idx: usize| {
            inputs.get(idx).is_some_and(|ch| ch.ref_level == PRO_REF_BOOST)
        };
        let mut word: u16 = 0;
        if is_boost(2) { word |= 0x0001; }
        if is_boost(3) { word |= 0x0002; }
        word
    }

    fn sync_pro_switch(&self) {
        let word = self.pro_switch_word();
        let followup = self.pro_followup_word();
        {
            let sent = self.sent_switch.borrow();
            if *sent == Some((word, followup)) {
                return;
            }
        }
        match self.vendor_out(REQ_SETTINGS, word, 0x003f) {
            Ok(()) => {}
            Err(e) => {
                log::warn!("Babyface Pro: switch word {word:#x} failed: {e}");
                return;
            }
        }
        match self.vendor_out(REQ_FOLLOWUP, followup, 0) {
            Ok(()) => {
                *self.sent_switch.borrow_mut() = Some((word, followup));
                // Fold phantom/pad caches so write_full_mixer semantics
                // stay uniform; the switch word cache is authoritative.
                let mut sp = self.sent_phantom.borrow_mut();
                for idx in 0..2 {
                    if let Some(ch) = self.state.inputs().get(idx) {
                        sp[idx] = Some(ch.phantom);
                    }
                }
                drop(sp);
                let mut sd = self.sent_pad.borrow_mut();
                for idx in 0..2 {
                    if let Some(ch) = self.state.inputs().get(idx) {
                        sd[idx] = Some(ch.pad);
                    }
                }
            }
            Err(e) => log::warn!("Babyface Pro: 0x21 follow-up failed: {e}"),
        }
    }
}

impl BabyfaceClassic {
    /// The server-free idle device-rate write (the JACK / direct-ALSA pro
    /// path). Sets the device clock while no owner holds the PCM; the driver
    /// adopts, commits and confirms the rate. Returns the confirmed rate.
    pub fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        let confirmed = self.hw.lock().unwrap().set_rate_idle(rate)?;
        /* Store the confirmed rate, not the requested one. */
        self.state.set_sample_rate(confirmed)?;
        Ok(confirmed)
    }

    /// Whether DSP meter packets are arriving.
    pub fn meters_available(&self) -> bool {
        self.pump_meters();
        self.meters
            .borrow()
            .last_packet
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
    }

    /// Software playback peaks, one per playback channel.
    pub fn playback_meters(&self) -> Vec<f32> {
        self.pump_meters();
        let n = self.state.playbacks().len().min(METER_PLAYBACKS);
        self.meters
            .borrow_mut()
            .take(self.variant.meter_playback_base(), n)
    }

    /// Hardware output peaks, one per output channel (FX bus excluded).
    pub fn output_meters(&self) -> Vec<f32> {
        self.pump_meters();
        let n = self.state.outputs().len().min(OUTPUTS);
        self.meters
            .borrow_mut()
            .take(self.variant.meter_output_base(), n)
    }

    /// Reads every pending driver event and folds meter packets in.
    fn pump_meters(&self) {
        let mut meters = self.meters.borrow_mut();
        let hw = self.hw.lock().unwrap();
        for _ in 0..512 {
            match hw.wait(Duration::ZERO) {
                Ok(true) => match hw.read_event() {
                    Ok(e) if e.kind == EV_METER => meters.apply(&e.data),
                    Ok(_) => {}
                    Err(_) => break,
                },
                _ => break,
            }
        }
    }
}

impl RmeDevice for BabyfaceClassic {
    fn model_name(&self) -> &str {
        self.variant.model()
    }

    fn serial_number(&self) -> Option<&str> {
        self.serial()
    }

    fn firmware_version(&self) -> Option<u32> {
        self.firmware()
    }

    fn hardware_revision(&self) -> Option<u32> {
        self.hardware_revision()
    }

    fn canonical_model(&self) -> &str {
        self.variant.model()
    }

    fn profile_id(&self) -> Option<crate::profile::ProfileId> {
        Some(self.variant.profile_id())
    }

    fn factory_main_out_channel(&self) -> f32 {
        self.state.factory_main_out_channel()
    }

    fn block5_tables(&self) -> &'static [crate::presets::Block5Table] {
        self.variant.profile().block5
    }

    fn is_connected(&self) -> bool {
        self.hw.lock().unwrap().is_connected()
    }

    fn open() -> Result<Self, Error> {
        Self::open_first()
    }

    fn begin_metering(&mut self) {
        self.arm();
    }

    fn meters(&self) -> Option<Vec<f32>> {
        self.pump_meters();
        let n = self.state.inputs().len().min(self.variant.inputs());
        Some(self.meters.borrow_mut().take(0, n))
    }

    fn playback_meters(&self) -> Option<Vec<f32>> {
        Some(BabyfaceClassic::playback_meters(self))
    }

    fn output_meters(&self, _post: bool) -> Option<Vec<f32>> {
        Some(BabyfaceClassic::output_meters(self))
    }

    fn input_meter_readings(&self) -> Option<Vec<MeterReading>> {
        self.pump_meters();
        let n = self.state.inputs().len().min(self.variant.inputs());
        Some(self.meters.borrow_mut().take_readings(0, n))
    }

    fn playback_meter_readings(&self) -> Option<Vec<MeterReading>> {
        self.pump_meters();
        let n = self.state.playbacks().len().min(METER_PLAYBACKS);
        Some(
            self.meters
                .borrow_mut()
                .take_readings(self.variant.meter_playback_base(), n),
        )
    }

    fn output_meter_readings(&self, _post: bool) -> Option<Vec<MeterReading>> {
        self.pump_meters();
        let n = self.state.outputs().len().min(OUTPUTS);
        Some(
            self.meters
                .borrow_mut()
                .take_readings(self.variant.meter_output_base(), n),
        )
    }

    fn flush_control_writes(&self) -> Result<(), Error> {
        match &self.worker {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }

    fn write_full_mixer(&mut self) -> Result<(), Error> {
        // An explicit full write arms the backend: the loaded model is
        // realised on the unit now.  This is the server startup path
        // (load, then write the full mixer); without it `sync` would
        // stay disarmed and nothing would reach the unit.
        self.armed.set(true);
        // The diff caches record queued writes; clearing them makes the
        // next sync re-send the whole model, preamps included.
        self.sent.borrow_mut().clear();
        self.sent_gain.borrow_mut().fill(None);
        self.sent_phantom.borrow_mut().fill(None);
        self.sent_pad.borrow_mut().fill(None);
        *self.sent_instrument.borrow_mut() = None;
        *self.sent_switch.borrow_mut() = None;
        self.sync();
        Ok(())
    }

    fn poll_events(&mut self) -> Result<(), Error> {
        if self
            .last_rate_poll
            .get()
            .is_none_or(|t| t.elapsed() >= RATE_POLL)
        {
            self.refresh_rate();
        }
        // Picks up edits made through the `*_mut` accessors.
        self.snap_mic_gains();
        self.sync();
        Ok(())
    }

    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= PHANTOM_BIT.len() {
            return Err(Error::InvalidChannel(format!("Input {idx} has no 48V")));
        }
        self.state.set_phantom(idx, on)?;
        self.sync();
        Ok(())
    }

    fn set_input_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_phantom(idx, on)
    }

    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        match self.variant {
            Variant::Classic => Err(Error::InvalidChannel(
                "the Babyface-classic has no pad".into(),
            )),
            Variant::Pro => {
                if idx >= 2 {
                    return Err(Error::InvalidChannel(format!(
                        "Input {idx} has no pad switch"
                    )));
                }
                let r = self.state.set_pad(idx, on);
                self.sync();
                r
            }
        }
    }

    fn set_input_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_pad(idx, on)
    }

    fn inputs_mut(&mut self) -> &mut [InputChannel] {
        self.state.inputs_mut()
    }

    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] {
        self.state.playbacks_mut()
    }

    fn outputs_mut(&mut self) -> &mut [OutputChannel] {
        self.state.outputs_mut()
    }

    fn settings_mut(&mut self) -> &mut DeviceSettings {
        self.state.settings_mut()
    }

    fn sample_rates(&self) -> &'static [u32] {
        self.state.sample_rates()
    }

    fn protocol_features(&self) -> bool {
        self.state.protocol_features()
    }

    fn loopback_supported(&self) -> bool {
        self.variant.profile().capabilities().loopback
    }

    fn low_cut_supported(&self) -> bool {
        self.variant.profile().capabilities().low_cut
    }

    fn phase_supported(&self) -> bool {
        self.variant.profile().capabilities().phase
    }

    fn output_balance_supported(&self) -> bool {
        self.variant.profile().capabilities().output_balance
    }

    fn capabilities(&self) -> DeviceCapabilities {
        self.variant.profile().capabilities()
    }

    fn stereo_split_supported(&self) -> bool {
        self.variant.profile().capabilities().stereo_split
    }

    fn class_compliant(&self) -> bool {
        self.variant.profile().capabilities().class_compliant
    }

    fn output_pair_count(&self) -> usize {
        self.state.output_pair_count()
    }

    fn output_display_order(&self) -> Vec<usize> {
        self.state.output_display_order()
    }

    fn matrix_uses_display_order(&self) -> bool {
        self.state.matrix_uses_display_order()
    }

    fn inputs(&self) -> &[InputChannel] {
        self.state.inputs()
    }

    fn playbacks(&self) -> &[PlaybackChannel] {
        self.state.playbacks()
    }

    fn outputs(&self) -> &[OutputChannel] {
        self.state.outputs()
    }

    fn settings(&self) -> &DeviceSettings {
        self.state.settings()
    }

    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error> {
        let r = self.state.set_volume(channel, output, volume);
        self.sync();
        r
    }

    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> {
        self.state.volume(channel, output)
    }

    fn matrix_cells_supported(&self) -> bool {
        self.state.matrix_cells_supported()
    }

    fn matrix_cell(&self, channel: ChannelId, block: usize) -> Option<f32> {
        self.state.matrix_cell(channel, block)
    }

    fn set_matrix_cell(
        &mut self,
        _channel: ChannelId,
        _block: usize,
        _gain: f32,
    ) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_matrix_cell"))
    }

    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        let r = self.state.set_pan(channel, output, pan);
        self.sync();
        r
    }

    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> {
        self.state.pan(channel, output)
    }

    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        let r = self.state.set_mute(channel, mute);
        self.sync();
        r
    }

    fn mute(&self, channel: ChannelId) -> Result<bool, Error> {
        self.state.mute(channel)
    }

    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        let r = self.state.set_solo(channel, solo);
        self.sync();
        r
    }

    fn solo(&self, channel: ChannelId) -> Result<bool, Error> {
        self.state.solo(channel)
    }

    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        // The classic carries its Hi-Z switch on input 2 (register
        // `0x17` bit 5, sent by `sync_classic_switches`). The Pro
        // has no decoded instrument write position: bits 2/3 of its
        // switch word carry the reference level of inputs 2/3.
        match self.variant {
            Variant::Classic => {
                if idx != INSTRUMENT_INPUT {
                    return Err(Error::InvalidChannel(format!(
                        "Input {idx} has no Hi-Z instrument switch"
                    )));
                }
            }
            Variant::Pro => return Err(unsupported(self.variant.model(), "set_instrument")),
        }
        self.state.set_instrument(idx, on)?;
        self.sync();
        Ok(())
    }

    fn set_input_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_instrument(idx, on)
    }

    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        if idx >= self.variant.gain_inputs() {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no mic gain"
            )));
        }
        let gain = match self.variant {
            Variant::Classic => mic_gain_snap(gain),
            Variant::Pro => gain.min(match idx {
                0 | 1 => PRO_MIC_GAIN_MAX_DB,
                _ => PRO_INST_GAIN_MAX,
            }),
        };
        let r = self.state.set_gain(idx, gain);
        self.sync();
        r
    }

    fn set_input_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        if idx >= self.variant.gain_inputs() {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no mic gain"
            )));
        }
        let gain = match self.variant {
            Variant::Classic => mic_gain_snap(gain),
            Variant::Pro => gain.min(match idx {
                0 | 1 => PRO_MIC_GAIN_MAX_DB,
                _ => PRO_INST_GAIN_MAX,
            }),
        };
        let r = self.state.set_input_gain(idx, gain);
        self.sync();
        r
    }

    fn set_input_level(&mut self, _idx: usize, _level: InputLevel) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_input_level"))
    }

    fn set_autoset(&mut self, _idx: usize, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_autoset"))
    }

    fn set_dynamics(&mut self, _channel: ChannelId, _dynamics: &Dynamics) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_dynamics"))
    }

    fn set_reverb(&mut self, _reverb: &Reverb) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_reverb"))
    }

    fn set_echo(&mut self, _echo: &Echo) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_echo"))
    }

    fn set_fx_return(&mut self, _output: usize, _db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_fx_return"))
    }

    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        // The four-word DDS clock quad: one word per base family,
        // DDS = 0x5f5e10000000 / (base * (1 + pitch / 100)), with
        // the family index in the low bits of wIndex. This is the
        // register-0x1b send law of
        // FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 4, shared
        // with the word-pair backend's pitch path. The model
        // adopts the clamped value only after every word sends.
        let pitch = pitch_percent.clamp(-5.0, 5.0);
        for (value, index) in pitch_dds_sends(pitch) {
            self.vendor_out(REQ_DDS, value, index)?;
        }
        // The quad latches on the next settings-word write: send the
        // composed options word after it, as the driver init order
        // does (quad, then settings word).
        self.vendor_out(REQ_OPTIONS, self.options_word(), 0x05cf)?;
        self.state.settings_mut().pitch_percent = pitch;
        Ok(())
    }

    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        // The rate follows the host stream, as on the UC; nothing is
        // written here.  Validate the request and show the rate the
        // driver actually runs at, so the model never displays a rate
        // the unit is not using until the next poll corrects it.  The
        // idle write is `set_sample_rate_idle`.
        if !self.sample_rates().contains(&rate) {
            return Err(Error::InvalidChannel(format!(
                "sample rate {rate} is not supported"
            )));
        }
        self.refresh_rate();
        Ok(())
    }

    fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        BabyfaceClassic::set_sample_rate_idle(self, rate)
    }

    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        // Pro only: the classic carries no loopback capability.
        // Every toggle writes the full 30-channel map (pair
        // `2*out`/`2*out+1` at the value, the rest 0); a partial
        // map does not reliably disengage.
        if self.variant != Variant::Pro {
            return Err(unsupported(self.variant.model(), "set_loopback"));
        }
        if out >= OUTPUTS / 2 {
            return Err(Error::InvalidChannel(format!("output pair {out}")));
        }
        self.write_loopback_map(&[out * 2, out * 2 + 1], on)?;
        for (idx, o) in self.state.outputs_mut().iter_mut().enumerate() {
            o.loopback = on && (idx == out * 2 || idx == out * 2 + 1);
        }
        Ok(())
    }

    fn set_loopback_channel(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        if self.variant != Variant::Pro {
            return Err(unsupported(self.variant.model(), "set_loopback_channel"));
        }
        if channel >= LOOPBACK_CHANNELS {
            return Err(Error::InvalidChannel(format!("output {channel}")));
        }
        self.write_loopback_map(&[channel], on)?;
        for (idx, o) in self.state.outputs_mut().iter_mut().enumerate() {
            o.loopback = on && idx == channel;
        }
        Ok(())
    }

    fn set_ms_proc(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_ms_proc"))
    }

    fn set_an12(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_an12"))
    }

    fn set_dim(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_dim"))
    }

    fn set_dim_with(&mut self, _on: bool, _amount_db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_dim_with"))
    }

    fn set_main_recall(&mut self, _db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_main_recall"))
    }

    fn set_main_out(&mut self, _pair: Option<usize>) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_main_out"))
    }

    fn set_main_out_b(&mut self, _pair: Option<usize>) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_main_out_b"))
    }

    fn set_mute_fx(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_mute_fx"))
    }

    fn set_external_input(
        &mut self,
        _on: bool,
        _source: Option<usize>,
        _gain_db: f32,
    ) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_external_input"))
    }

    fn set_cue_target(&mut self, _pair: Option<usize>) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_cue_target"))
    }

    fn set_pfl(&mut self, _channel: ChannelId, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_pfl"))
    }

    fn set_pfl_mode(&mut self, _pfl: bool, _exclusive: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_pfl_mode"))
    }

    fn set_speaker_b(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_speaker_b"))
    }

    fn set_mono(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_mono"))
    }

    fn set_speaker_b_linked(&mut self, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_speaker_b_linked"))
    }

    fn input_sync_status(&self) -> Vec<crate::device::InputSyncState> {
        match self.status_word() {
            Some(word) => Self::decode_input_sync(word),
            None => Vec::new(),
        }
    }

    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        // Bit 6 of the options word carries EQ for Record inverted
        // on this backend: the bit set means EQ for Record off.
        if self.state.settings().eq_for_record == on {
            return Ok(());
        }
        self.send_options_field(!on, SINGLE_SPEED_MASK)?;
        self.state.settings_mut().eq_for_record = on;
        Ok(())
    }

    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        if self.state.settings().optical_out_spdif == spdif {
            return Ok(());
        }
        self.send_options_field(spdif, OPTICAL_OUT_MASK)?;
        self.state.settings_mut().optical_out_spdif = spdif;
        Ok(())
    }

    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        if self.state.settings().spdif_professional == on {
            return Ok(());
        }
        self.send_options_field(on, SPDIF_PROFESSIONAL_MASK)?;
        self.state.settings_mut().spdif_professional = on;
        Ok(())
    }

    fn set_word_clock_single_speed(&mut self, _on: bool) -> Result<(), Error> {
        // Bit 6 is EQ for Record on this backend, not single-speed
        // word clock; the profile offers no single-speed row here.
        Err(unsupported(self.variant.model(), "set_word_clock_single_speed"))
    }

    fn set_cue(&mut self, _idx: usize, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_cue"))
    }

    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        let r = self.state.set_input_link(linked);
        self.sync();
        r
    }

    fn output_linked(&self, pair: usize) -> bool {
        self.state.output_linked(pair)
    }

    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        let r = self.state.set_output_linked(pair, linked);
        self.sync();
        r
    }

    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        let r = self.state.set_output_volume(pair, which, volume);
        self.sync();
        r
    }

    fn set_output_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let r = self.state.set_output_mute(pair, which, mute);
        self.sync();
        r
    }

    fn set_output_solo(&mut self, _pair: usize, _which: usize, _solo: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_output_solo"))
    }

    fn input_pair_linked(&self, pair: usize) -> bool {
        self.state.input_pair_linked(pair)
    }

    fn apply_input_eq(&mut self, _idx: usize, _eq: &InputEq) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "apply_input_eq"))
    }

    fn set_input_pair_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        let r = self.state.set_input_pair_linked(pair, linked);
        self.sync();
        r
    }

    fn set_input_volume(
        &mut self,
        pair: usize,
        which: usize,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        let r = self.state.set_input_volume(pair, which, output, volume);
        self.sync();
        r
    }

    fn set_input_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        let r = self.state.set_input_balance(pair, output, balance);
        self.sync();
        r
    }

    fn set_input_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let r = self.state.set_input_mute(pair, which, mute);
        self.sync();
        r
    }

    fn set_input_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        let r = self.state.set_input_solo(pair, which, solo);
        self.sync();
        r
    }

    fn playback_linked(&self, pair: usize) -> bool {
        self.state.playback_linked(pair)
    }

    fn set_playback_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        let r = self.state.set_playback_linked(pair, linked);
        self.sync();
        r
    }

    fn set_playback_volume(
        &mut self,
        pair: usize,
        which: usize,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        let r = self.state.set_playback_volume(pair, which, output, volume);
        self.sync();
        r
    }

    fn set_playback_balance(
        &mut self,
        pair: usize,
        output: usize,
        balance: i8,
    ) -> Result<(), Error> {
        let r = self.state.set_playback_balance(pair, output, balance);
        self.sync();
        r
    }

    fn set_playback_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let r = self.state.set_playback_mute(pair, which, mute);
        self.sync();
        r
    }

    fn set_playback_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        let r = self.state.set_playback_solo(pair, which, solo);
        self.sync();
        r
    }

    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        // Host-side trim: `desired()` multiplies every send of the
        // channel by the trim factor, like the UC mixer's Trim.
        let r = self.state.set_trim(channel, db);
        self.sync();
        r
    }

    fn set_phase(&mut self, _idx: usize, _invert: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_phase"))
    }

    fn set_input_phase_right(&mut self, _idx: usize, _invert: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_input_phase_right"))
    }

    fn set_input_gain_right(&mut self, _idx: usize, _gain: u32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_input_gain_right"))
    }

    fn set_output_phase(&mut self, _idx: usize, _invert: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_output_phase"))
    }

    fn set_no_trim(&mut self, _idx: usize, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_no_trim"))
    }

    fn set_fx_send(&mut self, _db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_fx_send"))
    }

    fn set_channel_fx_send(&mut self, _channel: ChannelId, _db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_channel_fx_send"))
    }

    fn set_stereo_split(&mut self, _pb: usize, _split: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_stereo_split"))
    }

    fn set_width(&mut self, _width: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_width"))
    }

    fn set_channel_width(&mut self, _channel: ChannelId, _width: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_channel_width"))
    }

    fn input_level_options(&self, idx: usize) -> Vec<(&'static str, u16)> {
        // Pro inputs 2/3 carry the three-state reference level
        // (−10 dBV / +4 dBu / Boost); every other channel offers none.
        if self.variant == Variant::Pro && (2..4).contains(&idx) {
            PRO_REF_OPTIONS.to_vec()
        } else {
            Vec::new()
        }
    }

    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        if self.variant != Variant::Pro || !(2..4).contains(&idx) {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no ref-level switch"
            )));
        }
        if !PRO_REF_OPTIONS.iter().any(|(_, code)| *code == raw) {
            return Err(Error::InvalidChannel(format!(
                "reference level code {raw} is not offered on input {idx}"
            )));
        }
        // The switch-word cache updates only after both sends
        // confirm, so a failed send retries on the next sync.
        self.state.inputs_mut()[idx].ref_level = raw;
        self.sync();
        Ok(())
    }

    fn set_eq_enabled(&mut self, _idx: usize, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_enabled"))
    }

    fn set_eq_band_type(
        &mut self,
        _idx: usize,
        _band: usize,
        _band_type: EqBandType,
    ) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_band_type"))
    }

    fn set_eq_band_freq(&mut self, _idx: usize, _band: usize, _freq_hz: u16) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_band_freq"))
    }

    fn set_eq_band_q(&mut self, _idx: usize, _band: usize, _q: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_band_q"))
    }

    fn set_eq_band_gain(&mut self, _idx: usize, _band: usize, _gain_db: f32) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_band_gain"))
    }

    fn set_eq_low_cut_enabled(&mut self, _idx: usize, _on: bool) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_low_cut_enabled"))
    }

    fn set_eq_low_cut_freq(&mut self, _idx: usize, _freq_hz: u16) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_low_cut_freq"))
    }

    fn set_eq_low_cut_slope(&mut self, _idx: usize, _slope_db_oct: u8) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_eq_low_cut_slope"))
    }

    fn set_output_eq(&mut self, _idx: usize, _eq: &InputEq) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_output_eq"))
    }

    fn set_sensitivity(&mut self, _idx: usize, _sensitivity: Sensitivity) -> Result<(), Error> {
        Err(unsupported(self.variant.model(), "set_sensitivity"))
    }

    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        let field = clock_field(source)?;
        self.vendor_out(REQ_OPTIONS, field, CLOCK_FIELD_MASK)?;
        self.state.settings_mut().clock_source = source.to_string();
        Ok(())
    }

    fn factory_channel_name(&self, channel: ChannelId) -> Option<String> {
        self.state.factory_channel_name(channel)
    }

    fn capture_scene(&self) -> Scene {
        // The inner mock state names its model with a `(mock)` suffix;
        // a real scene carries the canonical model name, or the GUI
        // compatibility check rejects this backend's own scenes.
        let mut scene = self.state.capture_scene();
        scene.model = self.canonical_model().to_string();
        scene
    }

    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error> {
        // The device-reported settings fields, kept so a failed
        // scene field send reverts to them instead of claiming the
        // scene value.
        let device_settings = (
            self.state.settings().optical_out_spdif,
            self.state.settings().spdif_professional,
            self.state.settings().eq_for_record,
        );
        // The mock compatibility check compares against its suffixed
        // model name; present the name it expects.
        let mut scene = scene.clone();
        scene.model = self.state.model_name().to_string();
        let r = self.state.apply_scene(&scene);
        self.snap_mic_gains();
        self.refresh_rate();
        match r {
            Ok(()) => {
                // The mix flush carries none of the options-word
                // settings fields. A scene change to one sends its
                // field; a failed send reverts that field and
                // reports the mismatch, as on the packed backend.
                let wanted = (
                    self.state.settings().optical_out_spdif,
                    self.state.settings().spdif_professional,
                    self.state.settings().eq_for_record,
                );
                // Bit 6 carries EQ for Record inverted: a wanted EQ
                // state sends the bit cleared.
                let fields = [
                    (wanted.0, device_settings.0, OPTICAL_OUT_MASK, false),
                    (wanted.1, device_settings.1, SPDIF_PROFESSIONAL_MASK, false),
                    (wanted.2, device_settings.2, SINGLE_SPEED_MASK, true),
                ];
                for (index, (want, device, mask, invert)) in fields.iter().enumerate() {
                    if want != device {
                        let bit = if *invert { !*want } else { *want };
                        if let Err(error) = self.send_options_field(bit, *mask) {
                            let s = self.state.settings_mut();
                            match index {
                                0 => s.optical_out_spdif = *device,
                                1 => s.spdif_professional = *device,
                                _ => s.eq_for_record = *device,
                            }
                            self.silence_model();
                            self.arm();
                            return Err(error);
                        }
                    }
                }
                self.arm()
            }
            Err(error) => {
                // Never leave a half-applied or default 0 dB mix on the
                // outputs when the saved scene cannot be restored.
                self.silence_model();
                self.arm();
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_sync_reports_only_the_optical_row_on_lock_bit_1() {
        use crate::device::SyncInput;
        // Optical locked and in sync, rate index 6 at bits 16-19.
        let word = (1 << 1) | (1 << 5) | (6 << 16);
        let sync = BabyfaceClassic::decode_input_sync(word);
        assert_eq!(sync.len(), 1);
        assert_eq!(sync[0].input, SyncInput::Optical);
        assert!(sync[0].lock && sync[0].sync);
        assert_eq!(sync[0].rate, Some(96_000));
        // Other lock bits are not this backend's row.
        let word = (1 << 0) | (1 << 2) | (1 << 3) | (2 << 12) | (2 << 20) | (2 << 24);
        assert!(BabyfaceClassic::decode_input_sync(word).is_empty());
        // A rate without lock still reports the row.
        let word = 1 << 16;
        let sync = BabyfaceClassic::decode_input_sync(word);
        assert_eq!(sync.len(), 1);
        assert!(!sync[0].lock);
        assert_eq!(sync[0].rate, Some(44_100));
    }

    #[test]
    fn level_encoding_matches_the_unit() {
        assert_eq!(level18(1.0), 0x8000);
        assert_eq!(level18(2.0), 0x10000);
        assert_eq!(level18(0.0), 0);
    }

    #[test]
    fn mixer_addresses_and_words_match_the_protocol() {
        assert_eq!(crosspoint_address(0, 0), 0);
        assert_eq!(crosspoint_address(2, 10), 58);
        assert_eq!(master_address(11), 0x3eb);
        assert_eq!(mixer_word(0x8000), (0x2000, 0));
        assert_eq!(mixer_word(0x10000), (0x4000, 0));
        assert_eq!(mixer_word(0x8001), (0x2000, 0x4000));
    }

    #[test]
    fn settings_field_masks_are_single_bits_off_the_clock_field() {
        // Each field-scoped send updates one options-word bit and
        // never touches the clock field bits 0..3 (mask 0x000f).
        for mask in [OPTICAL_OUT_MASK, SPDIF_PROFESSIONAL_MASK, SINGLE_SPEED_MASK] {
            assert_eq!(mask.count_ones(), 1);
            assert_eq!(mask & CLOCK_FIELD_MASK, 0);
        }
        assert_eq!(OPTICAL_OUT_MASK, 0x0400);
        assert_eq!(SPDIF_PROFESSIONAL_MASK, 0x0080);
        assert_eq!(SINGLE_SPEED_MASK, 0x0040);
    }

    #[test]
    fn pitch_dds_quad_carries_one_word_per_family_and_clamps() {
        let nominal = pitch_dds_sends(0.0);
        for (family, (_, index)) in nominal.iter().enumerate() {
            assert_eq!(index & 0x0003, family as u16);
        }
        // A positive pitch raises every frequency, so every DDS
        // word (value and index high bits as one number) drops.
        let raised = pitch_dds_sends(5.0);
        for (n, r) in nominal.iter().zip(raised.iter()) {
            let word = |s: &(u16, u16)| ((s.0 as u64) << 16) | ((s.1 & 0xff00) as u64);
            assert!(word(r) < word(n));
        }
        assert_eq!(pitch_dds_sends(99.0), pitch_dds_sends(5.0));
        assert_eq!(pitch_dds_sends(-99.0), pitch_dds_sends(-5.0));
    }

    #[test]
    fn clock_fields_match_the_options_word_law() {
        assert_eq!(clock_field("Internal").unwrap(), 1);
        assert_eq!(clock_field("Optical In").unwrap(), 4);
        assert_eq!(clock_field("SPDIF In").unwrap(), 2);
        assert_eq!(clock_field("ADAT In").unwrap(), 4);
        assert!(clock_field("Word Clock").is_err());
        assert!(clock_field("Optical").is_err());
        assert!(clock_field("").is_err());
    }

    #[test]
    fn every_profile_clock_name_has_an_encoding() {
        // The profile owns the offered names; this backend encodes
        // them. The two sets must stay identical in coverage.
        for variant in [Variant::Classic, Variant::Pro] {
            for name in variant.profile().clock_sources {
                assert!(
                    clock_field(name).is_ok(),
                    "{name} on {:?}",
                    variant.profile().id
                );
            }
        }
    }

    #[test]
    fn mic_gain_raw_zero_is_0_db_then_3_db_steps() {
        assert_eq!(mic_gain_raw(0), 0);
        assert_eq!(mic_gain_raw(9), 1);
        assert_eq!(mic_gain_raw(39), 11);
        assert_eq!(mic_gain_raw(60), 18);
        assert_eq!(mic_gain_snap(0), 0);
        assert_eq!(mic_gain_snap(9), 9);
        assert_eq!(mic_gain_snap(60), 60);
    }

    #[test]
    fn mic_gain_snaps_to_the_unit_grid() {
        assert_eq!(mic_gain_snap(0), 0);
        assert_eq!(mic_gain_snap(4), 0);
        assert_eq!(mic_gain_snap(5), 9);
        assert_eq!(mic_gain_snap(6), 9);
        assert_eq!(mic_gain_snap(7), 9);
        assert_eq!(mic_gain_snap(8), 9);
        assert_eq!(mic_gain_snap(40), 39);
        assert_eq!(mic_gain_snap(99), 60);
    }

    #[test]
    fn trim_factors_match_the_db_law() {
        assert_eq!(trim_factor(0.0), 1.0);
        assert!((trim_factor(-20.0) - 0.1).abs() < 1e-6);
        assert_eq!(trim_factor(-100.0), trim_factor(-65.0));
        assert_eq!(trim_factor(10.0), 1.0);
    }

    #[test]
    fn meter_below_range_and_power_decode() {
        let mut p = meter_packet(&[(0, 31), (1, 32)]);
        // Slot 0 power at -12 dBFS RMS (a quarter of full scale).
        let power = (0.25 * 0.25 * METER_POWER_FULL_SCALE) as u64;
        p[0..8].copy_from_slice(&power.to_le_bytes());
        // Slot 1 power at the below-range mark.
        p[8..16].copy_from_slice(&31u64.to_le_bytes());
        let mut m = DspMeters::default();
        m.apply(&p);
        let readings = m.take_readings(0, 2);
        assert!((readings[0].0 - 0.25).abs() < 1e-4, "power RMS: {readings:?}");
        assert_eq!(readings[0].1, 0.0, "peak at the mark is below range");
        assert_eq!(readings[1].0, 0.0, "power at the mark is below range");
        assert!((readings[1].1 - 32.0 / METER_FULL_SCALE).abs() < 1e-12);
        assert!(!readings[0].2);
    }

    fn meter_packet(peaks: &[(usize, u32)]) -> Vec<u8> {
        let mut p = vec![0u8; METER_PACKET];
        for &(slot, v) in peaks {
            let o = METER_SLOTS * 8 + slot * 4;
            p[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        p
    }

    #[test]
    fn meter_packet_slots_and_peak_hold() {
        let mut m = DspMeters::default();
        // -20 dBFS on playback 1, routed to AN1 (out 0).
        let tenth = (METER_FULL_SCALE / 10.0) as u32;
        m.apply(&meter_packet(&[(10, tenth), (24, tenth)]));
        m.apply(&meter_packet(&[(10, tenth / 2), (0, 1 << 27)]));
        let inputs = m.take(0, INPUTS);
        assert_eq!(inputs[0], 1.0);
        let pb = m.take(METER_PLAYBACK_BASE, 2);
        assert!(
            (pb[0] - 0.1).abs() < 1e-4,
            "held peak, not the later lower one"
        );
        assert_eq!(pb[1], 0.0);
        let out = m.take(METER_OUTPUT_BASE, OUTPUTS);
        assert!((out[0] - 0.1).abs() < 1e-4);
        // Taking resets the hold.
        assert_eq!(m.take(METER_PLAYBACK_BASE, 1), vec![0.0]);
        // Short packets are ignored.
        m.apply(&[0u8; 16]);
        assert_eq!(m.take(0, 1), vec![0.0]);
    }

    #[test]
    fn pro_mic_gain_packing_matches_the_driver_flush() {
        assert_eq!(pro_mic_gain_packed(0), 0);
        assert_eq!(pro_mic_gain_packed(62), 84);
        assert_eq!(pro_mic_gain_packed(63), 116);
        assert_eq!(pro_mic_gain_packed(65), 180);
        assert_eq!(pro_mic_gain_packed(9), 3);
        assert_eq!(pro_mic_gain_packed(99), 180);
    }

    #[test]
    fn pro_meter_packet_slot_bases() {
        let mut m = DspMeters::new(Variant::Pro.meter_slots());
        let mut p = vec![0u8; Variant::Pro.meter_slots() * 12];
        let tenth = (METER_FULL_SCALE / 10.0) as u32;
        // Slot 12 = playback 0, slot 26 = output 0, slot 11 = input 11.
        for slot in [11usize, 12, 26] {
            let o = 40 * 8 + slot * 4;
            p[o..o + 4].copy_from_slice(&tenth.to_le_bytes());
        }
        m.apply(&p);
        assert!((m.take(11, 1)[0] - 0.1).abs() < 1e-4);
        assert!((m.take(12, 1)[0] - 0.1).abs() < 1e-4);
        assert!((m.take(26, 1)[0] - 0.1).abs() < 1e-4);
        // A classic-length packet is short for the Pro and ignored.
        m.apply(&vec![0u8; METER_PACKET]);
        assert_eq!(m.take(12, 1), vec![0.0]);
    }

    #[test]
    fn pro_variant_geometry() {
        assert_eq!(Variant::Pro.stride(), 26);
        assert_eq!(Variant::Pro.inputs(), 12);
        assert_eq!(Variant::Pro.gain_inputs(), 4);
        assert_eq!(Variant::Pro.meter_slots(), 40);
        assert_eq!(Variant::Pro.meter_playback_base(), 12);
        assert_eq!(Variant::Pro.meter_output_base(), 26);
        assert_eq!(Variant::Classic.stride(), STRIDE);
    }
}
