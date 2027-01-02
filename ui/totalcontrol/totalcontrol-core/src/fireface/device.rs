//! Fireface UC/UCX userspace device model over the kernel hwdep transport.
//!
//! The kernel exposes a raw hwdep node instead of device-model ALSA controls,
//! so all routing, fader, preamp, meter and scene logic lives here.
//!
//! Both models share the TotalControl [`RmeDevice`] surface, but their protocol
//! paths are kept separate:
//!
//! - **UC**: EP0 vendor requests, 14-bit linear matrix gains, 6-bit output
//!   attenuator, no EQ/dynamics.
//! - **UCX**: IF1 register words, 15-bit signed matrix coefficients, channel
//!   DSP settings, 244-byte meter packets.
//!
//! Uncertain or undecoded behaviour is marked `TODO`/`Uncertain` in the code
//! and collected in `docs/PROTOCOL-COMPLETE.md`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::channel::{
    ChannelId, ChannelType, Dynamics, Echo, EqBandType, InputChannel, InputEq, InputLevel,
    OutputChannel, PlaybackChannel, Reverb, Sensitivity,
};
use crate::device::{
    linked_output_volumes, mirror_input_strip, output_balance_from_volumes,
    output_balance_to_volumes, DeviceSettings, InputSyncState, MeterReading, RmeDevice, SyncInput,
    TalkbackConfig,
};
use crate::error::Error;
use crate::scene::{MatrixOverride, Scene};

use super::abi::*;
use super::control_worker::{AsyncWriter, BatchOp, ControlSink};
use super::hwdep::{self, Direction, Event, Hwdep};
use super::models::Personality;
use super::protocol::{self, uc, ucx, MeterKind, MeterPacket, Source, UcMeterPacket, UcRmsPacket};
use super::settings::ChannelSettings;

const PAIRS: usize = 9;
const BLOCKS: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    Uc,
    Ucx,
}

impl Model {
    /// The profile an unopened unit of this model resolves to at
    /// enumeration time, before the transport reports its personality.
    /// The one place this mapping is decided.
    pub fn profile_id(self) -> crate::profile::ProfileId {
        match self {
            Model::Uc => crate::profile::ProfileId::UcPc,
            Model::Ucx => crate::profile::ProfileId::UcxIf0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::Uc => "Fireface UC",
            Model::Ucx => "Fireface UCX",
        }
    }

    /// Map a USB product id to the host profile.  The driver does not name
    /// a model; the product id is a hardware fact and the name lives here.
    fn from_usb(_vendor: u32, product: u32) -> Option<Self> {
        if is_uc(product) {
            Some(Model::Uc)
        } else if is_ucx(product) {
            Some(Model::Ucx)
        } else {
            None
        }
    }
}

/// Identity and capabilities reported by the kernel hwdep node.
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub card: i32,
    pub model: Model,
    pub personality: Personality,
    pub iso: bool,
    pub caps: u32,
    pub channels: usize,
    pub inputs: usize,
    pub outputs: usize,
    pub playback: usize,
    pub matrix_sources: usize,
    pub meter_bytes: usize,
    pub state_ep: u32,
    pub meter_ep: u32,
    pub status_ep: u32,
    pub rate: u32,
    pub firmware: u32,
    pub name: String,
    pub serial: String,
    /// The hwdep ABI version the driver reports for this unit.
    pub abi: u32,
}

impl DeviceInfo {
    /// A driver serves this build iff its ABI is at least ours (newer is
    /// forward-compatible). An older driver is *incompatible*: present but
    /// not usable, surfaced in the selector rather than hidden.
    pub fn abi_compatible(&self) -> bool {
        self.abi >= ABI_VERSION
    }
    fn from_abi(card: i32, info: HwdepInfo) -> Option<Self> {
        let model = Model::from_usb(info.vendor, info.product)?;
        let iso = match info.transport {
            XPORT_INTERRUPT => false,
            XPORT_ISO => true,
            _ => return None,
        };
        let personality = Personality::from_model(model, iso)?;
        Some(Self {
            card,
            model,
            personality,
            iso,
            caps: info.caps,
            channels: info.channels as usize,
            inputs: info.inputs as usize,
            outputs: info.outputs as usize,
            playback: info.playback as usize,
            matrix_sources: info.matrix_sources as usize,
            meter_bytes: info.meter_bytes as usize,
            state_ep: info.state_ep,
            meter_ep: info.meter_ep,
            status_ep: info.status_ep,
            rate: info.rate,
            firmware: info.firmware,
            name: model.name().to_string(),
            serial: info.serial_str(),
            abi: info.abi,
        })
    }
}

/// Stable identity of one physical Fireface unit.  The card index changes
/// across reconnects and personality switches; the serial does not.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceIdentity {
    pub model: Model,
    pub serial: String,
}

impl DeviceInfo {
    /// Warn when the reported geometry does not meet the profile
    /// requirements.  Connect continues: the requirement values are
    /// characterised per personality, and a hard refusal on a driver
    /// semantics difference would brick a working unit.  The warning
    /// keeps the mismatch visible instead of silent.
    pub fn check_requirements(&self) {
        let profile = crate::fireface::models::profile_for_personality(self.personality);
        let req = &profile.requires;
        let short = |label: &str, got: usize, min: usize| {
            if got < min {
                log::warn!(
                    "{label} count {got} below profile minimum {min} for {}",
                    self.name
                );
            }
        };
        short("inputs", self.inputs, req.min_inputs);
        short("outputs", self.outputs, req.min_outputs);
        short("playback", self.playback, req.min_playback);
        if let Some(meter_len) = req.meter_len {
            if self.meter_bytes as u32 != meter_len {
                log::warn!(
                    "meter length {} differs from profile expectation {meter_len} for {}",
                    self.meter_bytes,
                    self.name
                );
            }
        }
    }

    pub fn identity(&self) -> DeviceIdentity {
        DeviceIdentity {
            model: self.model,
            serial: self.serial.clone(),
        }
    }
}

/// The raw transport a [`Fireface`] drives.  Kept as a trait so the device
/// model can be tested without hardware and so a future direct-libusb
/// transport can plug in without duplicating the model.
pub trait ControlTransport: Send {
    fn info(&self) -> &DeviceInfo;
    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error>;
    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error>;
    fn wait(&self, timeout: Duration) -> Result<bool, Error>;
    fn read_event(&self) -> Result<Event, Error>;
    fn is_connected(&self) -> bool;

    /// Transport health counters, when the backend has them.
    fn counters(&self) -> Option<HwdepCounters> {
        None
    }

    /// The server-free idle device-rate write, when the backend has it.
    /// `None` means the backend has no idle-rate command. `Some(Ok(rate))`
    /// is the confirmed device rate; `Some(Err(e))` is a refusal (e.g. an
    /// owner holds the PCM).
    fn set_rate_idle(&self, rate: u32) -> Option<Result<u32, Error>> {
        let _ = rate;
        None
    }
}

struct HwdepTransport {
    hw: Hwdep,
    info: DeviceInfo,
}

/// Shares the Fireface transport mutex with the control-I/O worker, so
/// worker writes and backend reads stay serialized on one handle.
struct TransportSink(Arc<Mutex<Box<dyn ControlTransport>>>);

impl ControlSink for TransportSink {
    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.0
            .lock()
            .unwrap()
            .vendor(request, direction, value, index, data)
    }

    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        self.0.lock().unwrap().write_words(words)
    }
}

impl HwdepTransport {
    fn new(hw: Hwdep, info: DeviceInfo) -> Self {
        Self { hw, info }
    }
}

impl ControlTransport for HwdepTransport {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error> {
        Ok(self.hw.vendor(request, direction, value, index, data)?)
    }

    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        Ok(self.hw.write_words(words)?)
    }

    fn wait(&self, timeout: Duration) -> Result<bool, Error> {
        Ok(self.hw.wait(timeout)?)
    }

    fn read_event(&self) -> Result<Event, Error> {
        Ok(self.hw.read_event()?)
    }

    fn is_connected(&self) -> bool {
        self.hw.is_connected()
    }

    fn counters(&self) -> Option<HwdepCounters> {
        self.hw.counters().ok()
    }

    fn set_rate_idle(&self, rate: u32) -> Option<Result<u32, Error>> {
        Some(self.hw.set_rate_idle(rate).map_err(Error::from))
    }
}

/// A decoded UCX meter bank.  The device rotates five packet types; a bank
/// keeps the latest value of each.
#[derive(Clone, Debug, Default)]
struct MeterBank {
    inputs_post: [u64; 18],
    inputs_pre: [u64; 18],
    playback: [u64; 18],
    pre_effects: [u64; 18],
    post_effects: [u64; 18],
    inputs_post_peak: [u32; 18],
    inputs_pre_peak: [u32; 18],
    playback_peak: [u32; 18],
    pre_effects_peak: [u32; 18],
    post_effects_peak: [u32; 18],
    fx_in: u64,
    fx_out: u64,
    fx_peak_in: u32,
    fx_peak_out: u32,
}

impl MeterBank {
    fn apply(&mut self, p: &MeterPacket) {
        match p.kind {
            MeterKind::InputsPostEffects => {
                self.inputs_post.copy_from_slice(&p.power[..18]);
                self.inputs_post_peak.copy_from_slice(&p.peak);
            }
            MeterKind::InputsPreEffects => {
                self.inputs_pre.copy_from_slice(&p.power[..18]);
                self.inputs_pre_peak.copy_from_slice(&p.peak);
            }
            MeterKind::Playback => {
                self.playback.copy_from_slice(&p.power[..18]);
                self.playback_peak.copy_from_slice(&p.peak);
            }
            MeterKind::OutputsPreEffects => {
                self.pre_effects.copy_from_slice(&p.power[..18]);
                self.pre_effects_peak.copy_from_slice(&p.peak);
                self.fx_in = p.fx_power[0];
                self.fx_out = p.fx_power[1];
                self.fx_peak_in = p.fx_peak[0];
                self.fx_peak_out = p.fx_peak[1];
            }
            MeterKind::OutputsPostEffects => {
                self.post_effects.copy_from_slice(&p.power[..18]);
                self.post_effects_peak.copy_from_slice(&p.peak);
                self.fx_in = p.fx_power[0];
                self.fx_out = p.fx_power[1];
                self.fx_peak_in = p.fx_peak[0];
                self.fx_peak_out = p.fx_peak[1];
            }
        }
    }

    fn fx(&self, out: bool) -> f32 {
        let p = if out { self.fx_out } else { self.fx_in };
        db_to_linear(protocol::power_dbfs(p))
    }

    fn fx_peak_level(&self, out: bool) -> f32 {
        let p = if out {
            self.fx_peak_out
        } else {
            self.fx_peak_in
        };
        db_to_linear(protocol::peak_dbfs(p))
    }

    /// The standard input tap: the pre-effects page (tag `0x55555555`).
    fn input(&self, i: usize) -> f32 {
        let p = self.inputs_pre.get(i).copied().unwrap_or(0);
        db_to_linear(protocol::power_dbfs(p))
    }

    fn input_peak(&self, i: usize) -> f32 {
        let p = self.inputs_pre_peak.get(i).copied().unwrap_or(0);
        db_to_linear(protocol::peak_dbfs(p))
    }

    /// The Post FX input tap: the post-effects page (tag `0x11111111`).
    fn input_post(&self, i: usize) -> f32 {
        let p = self.inputs_post.get(i).copied().unwrap_or(0);
        db_to_linear(protocol::power_dbfs(p))
    }

    fn input_post_peak(&self, i: usize) -> f32 {
        let p = self.inputs_post_peak.get(i).copied().unwrap_or(0);
        db_to_linear(protocol::peak_dbfs(p))
    }

    fn playback(&self, i: usize) -> f32 {
        db_to_linear(protocol::power_dbfs(
            self.playback.get(i).copied().unwrap_or(0),
        ))
    }

    fn playback_peak(&self, i: usize) -> f32 {
        db_to_linear(protocol::peak_dbfs(
            self.playback_peak.get(i).copied().unwrap_or(0),
        ))
    }

    fn output(&self, i: usize, post: bool) -> f32 {
        let p = if post {
            self.post_effects.get(i).copied().unwrap_or(0)
        } else {
            self.pre_effects.get(i).copied().unwrap_or(0)
        };
        db_to_linear(protocol::power_dbfs(p))
    }

    fn output_peak(&self, i: usize, post: bool) -> f32 {
        let p = if post {
            self.post_effects_peak.get(i).copied().unwrap_or(0)
        } else {
            self.pre_effects_peak.get(i).copied().unwrap_or(0)
        };
        db_to_linear(protocol::peak_dbfs(p))
    }
}

/// Latest UC meter levels.  The `0x85` stream fills a channel's level only
/// when the detector publishes a new value and fills other pages with the
/// bottom code, so every page merges its records into the held maximum.
#[derive(Clone, Debug)]
struct UcMeterBank {
    /// Display order: 0..8 analog, 8..18 S/PDIF and ADAT.  This is the
    /// data-page peak word.
    input: [f32; 18],
    /// Device input RMS from the flag-page input bank.
    input_rms: [f32; 18],
    /// Device input OVR flags from the data-page low halfword/byte.
    input_ovr: [bool; 18],
    playback: [f32; 18],
    playback_rms: [f32; 18],
    output: [f32; 18],
    /// Device output RMS: channels 0..3 from the flag page's truncated
    /// bank and channels 4..17 from the data-page header's seven pairs.
    output_rms: [f32; 18],
    /// Device-side consecutive-over sample counts per channel, decoded
    /// from each data page's OVR word.
    playback_over: [u8; 18],
    output_over: [u8; 18],
    playback_ovr: [bool; 18],
    output_ovr: [bool; 18],
}

impl Default for UcMeterBank {
    fn default() -> Self {
        Self {
            input: [f32::NEG_INFINITY; 18],
            input_rms: [0.0; 18],
            input_ovr: [false; 18],
            playback: [f32::NEG_INFINITY; 18],
            playback_rms: [0.0; 18],
            output: [f32::NEG_INFINITY; 18],
            output_rms: [0.0; 18],
            playback_over: [0; 18],
            output_over: [0; 18],
            playback_ovr: [false; 18],
            output_ovr: [false; 18],
        }
    }
}

impl UcMeterBank {
    /// A data-page record replaces the held level: the record refreshes
    /// every page with the detector's current value (verified on hardware:
    /// records rise and fall page by page, 197 down-moves vs 178 up-moves
    /// on one stream).  A zero record is a real silence reading; release.
    /// A no-data record (the `0x1fff`/`0x47ffff` filler, packet noise
    /// outside the meter's own range) means the detector did not refresh
    /// this channel, so the held value stays.
    fn set_level(slot: &mut [f32], channel: usize, record: u32, db: Option<f32>) {
        if record == 0 {
            slot[channel] = f32::NEG_INFINITY;
            return;
        }
        if let Some(db) = db {
            slot[channel] = db;
        }
    }

    /// Set a UC Peak/OVR record the same way.  Playback and hardware-output
    /// records use the same shape: the low word is OVR and the high word is
    /// a linear 16-bit Peak, so the level decoder reads the upper word.
    fn set_peak(slot: &mut [f32], channel: usize, record: u32) {
        if record == 0 {
            slot[channel] = f32::NEG_INFINITY;
            return;
        }
        if let Some(db) = protocol::uc_playback_dbfs(record) {
            slot[channel] = db;
        }
    }

    fn apply(&mut self, packet: &UcMeterPacket) {
        // Analog and digital input records use the linear peak scale in
        // both personalities, like playback and hardware outputs.
        for channel in 0..UcMeterPacket::ANALOG_INPUT_COUNT {
            let record = packet.analog_input(channel);
            Self::set_level(
                &mut self.input,
                channel,
                record,
                protocol::uc_analog_input_dbfs(record),
            );
            self.input_ovr[channel] = packet.analog_input_ovr(channel);
        }
        for channel in 0..UcMeterPacket::DIGITAL_INPUT_COUNT {
            let record = packet.digital_input(channel);
            Self::set_level(
                &mut self.input,
                UcMeterPacket::ANALOG_INPUT_COUNT + channel,
                record,
                protocol::uc_digital_dbfs(record),
            );
            self.input_ovr[UcMeterPacket::ANALOG_INPUT_COUNT + channel] =
                packet.digital_input_ovr(channel);
        }
        for channel in 0..18 {
            let record = packet.playback(channel);
            Self::set_peak(&mut self.playback, channel, record);
            self.playback_ovr[channel] = packet.playback_ovr(channel);
            let record = packet.output(channel);
            Self::set_peak(&mut self.output, channel, record);
            self.output_ovr[channel] = packet.output_ovr(channel);
            self.playback_over[channel] = packet.playback_over_run(channel);
            self.output_over[channel] = packet.output_over_run(channel);
        }
        // The data-page header publishes the remaining output RMS bank.
        // Channels 0..3 stay on the flag page.
        for channel in protocol::UC_OUTPUT_RMS_CHANNELS..18 {
            let word = packet.output_header_rms(channel);
            // A value above the full-scale sine power is status, not a
            // level; keep the previous bar instead of pegging it.
            if word > 0x4000_0000 {
                continue;
            }
            let rms = protocol::uc_output_header_rms_linear(word);
            // A status value can sit below the full-scale check.  A real
            // RMS word cannot exceed the matching output peak word.
            let peak = db_to_linear(
                protocol::uc_playback_dbfs(packet.output(channel)).unwrap_or(f32::NEG_INFINITY),
            );
            if rms > 0.0 && (peak <= 0.0 || rms > peak * 1.01) {
                continue;
            }
            self.output_rms[channel] = rms;
        }
    }

    /// Apply one complete heartbeat: the RMS half then the peak half.
    /// Role is positional by contract with the driver.
    fn apply_heartbeat(&mut self, data: &[u8]) -> bool {
        let half = UcMeterPacket::LEN;
        if data.len() != 2 * half {
            return false;
        }
        let (rms, peak) = data.split_at(half);
        if let Some(p) = UcRmsPacket::parse_rms_page(rms) {
            self.apply_rms(&p);
        }
        if let Some(p) = UcMeterPacket::parse_peak_page(peak) {
            self.apply(&p);
        }
        true
    }

    fn apply_rms(&mut self, packet: &UcRmsPacket) {
        for channel in 0..18 {
            self.input_rms[channel] = protocol::uc_playback_rms_linear(packet.input(channel));
        }
        for channel in 0..18 {
            self.playback_rms[channel] = protocol::uc_playback_rms_linear(packet.playback(channel));
        }
        for channel in 0..protocol::UC_OUTPUT_RMS_CHANNELS {
            self.output_rms[channel] = protocol::uc_playback_rms_linear(packet.output(channel));
        }
    }

    /// Linear amplitude of a held dBFS value.  The page's over region tops
    /// at +6.02 dB; garbage records below that cannot exceed the meter's
    /// own over range.
    fn level(&self, db: f32) -> f32 {
        db_to_linear(db.min(6.0206))
    }

    fn input(&self, channel: usize) -> f32 {
        self.level(self.input[channel])
    }

    fn input_rms(&self, channel: usize) -> f32 {
        self.input_rms[channel]
    }

    fn input_ovr(&self, channel: usize) -> bool {
        self.input_ovr[channel]
    }

    fn playback(&self, channel: usize) -> f32 {
        self.level(self.playback[channel])
    }

    fn playback_rms(&self, channel: usize) -> f32 {
        self.playback_rms[channel]
    }

    fn output(&self, channel: usize) -> f32 {
        self.level(self.output[channel])
    }

    /// The row bar's device RMS level.  Channels 0..3 use the flag-page
    /// bank and channels 4..17 the data-page header.  The device words are
    /// post-fader and already include the row fader; the display applies
    /// only the row mute.
    fn output_rms(&self, channel: usize) -> f32 {
        self.output_rms[channel]
    }

    fn output_over_run(&self, channel: usize) -> u8 {
        self.output_over[channel]
    }

    /// The data-page input record is the device's peak word, so the peak
    /// line uses it directly.  The bar is the separate flag-page RMS.
    fn input_peak(&self, channel: usize) -> f32 {
        self.input(channel)
    }

    fn playback_peak(&self, channel: usize) -> f32 {
        self.playback(channel)
    }

    fn playback_ovr(&self, channel: usize) -> bool {
        self.playback_ovr[channel]
    }

    fn playback_over_run(&self, channel: usize) -> u8 {
        self.playback_over[channel]
    }

    fn output_peak(&self, channel: usize) -> f32 {
        self.output(channel)
    }

    fn output_ovr(&self, channel: usize) -> bool {
        self.output_ovr[channel]
    }
}

fn db_to_linear(db: f32) -> f32 {
    if db >= 6.0 {
        2.0
    } else if db <= -65.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// The UCX output meter packet is in DSP/display order (AN1/2 first,
/// Phones fourth); TotalControl's output model is Phones-first.  `order` is the
/// profile's display -> internal pair list.
fn reorder_output_meters(raw: &[f32], order: &[usize]) -> Vec<f32> {
    let mut out = vec![0.0; raw.len()];
    for (display, &internal) in order.iter().enumerate() {
        let src = display * 2;
        let dst = internal * 2;
        if src + 1 < raw.len() && dst + 1 < out.len() {
            out[dst] = raw[src];
            out[dst + 1] = raw[src + 1];
        }
    }
    out
}

/// Copy the UI EQ model into the hardware register model.  Shared by
/// inputs and outputs; UCX hardware exposes the same DSP block on both.
fn apply_eq_to_settings(
    eq: &InputEq,
    s: &mut ChannelSettings,
    key: crate::device::GenerationKey,
) {
    let q_limits = crate::presets::eq_q_range(key);
    s.eq.on = eq.enabled;
    s.low_cut.on = eq.low_cut_enabled;
    s.low_cut.freq = eq.low_cut_freq_hz.clamp(20, 500);
    s.low_cut.slope = match eq.low_cut_slope_db_oct {
        6 => 0,
        12 => 1,
        18 => 2,
        24 => 3,
        _ => 1,
    };
    for (i, band) in eq.bands.iter().enumerate() {
        s.eq.bands[i].freq = band.freq_hz.clamp(20, 20_000);
        s.eq.bands[i].q10 =
            (band.q * 10.0).round().clamp(q_limits.0 * 10.0, q_limits.1 * 10.0) as u8;
        s.eq.bands[i].gain_tenths = (band.gain_db * 10.0).round().clamp(-200.0, 200.0) as i16;
        // Band 2 is fixed to Bell.  Band 1 has Bell and Low Shelf; band 3
        // has Bell, High Shelf and Hi Cut.  Anything else is normalised to
        // Bell so a legacy scene or caller cannot write a type the unit
        // does not have.
        s.eq.bands[i].kind = match (i, band.band_type) {
            (1, _) => 0,
            (0, EqBandType::LowShelf) => 1,
            (0, _) => 0,
            (2, EqBandType::HighShelf) => 1,
            (2, EqBandType::LowPass) => 2,
            (2, _) => 0,
            _ => 0,
        };
    }
}

/// Reorder scene channels into the current profile's channel order by name.
/// Scenes from an older profile can have the same channel count but a
/// different row order (the UCX playback row was once Phones-first).  Names
/// are the stable topology key; IDs are local indices and must never be
/// copied from a scene.
fn scene_order_by_name(current: &[String], saved: &[String]) -> Vec<usize> {
    use std::collections::VecDeque;
    let mut buckets: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (idx, name) in saved.iter().enumerate() {
        buckets.entry(name.as_str()).or_default().push_back(idx);
    }
    current
        .iter()
        .enumerate()
        .map(|(fallback, name)| {
            buckets
                .get_mut(name.as_str())
                .and_then(VecDeque::pop_front)
                .unwrap_or(fallback)
        })
        .collect()
}

/// The device state that can be read back.
///
/// The UC reads `0x10` and `0x17` completely.  The UCX uses its requested
/// full dump for the input preamp group and output references, plus the
/// live gain/volume maps for changes the front panel reports.  The options
/// word has its own read path.  Matrix masters, loopback and record dry
/// remain host-cached or scene-written.
#[derive(Clone, Debug, Default)]
pub struct ReadableState {
    /// True when this snapshot comes from a requested word dump: the
    /// dump supplies the preamp group and output references; the
    /// option word still comes from its own read path.
    pub from_word_dump: bool,
    /// True when the requested full dump is present.  Without it the
    /// dump preamp/reference fields are not claimed.
    pub dump_ready: bool,
    pub clock_source: String,
    pub optical_out_spdif: bool,
    pub spdif_professional: bool,
    /// UC word-clock termination (options bit 0).
    pub word_clock_termination: bool,
    /// Standalone-MIDI gate (word `0x3d43`).
    pub standalone_midi: bool,
    /// UC word-clock single speed (options bit 6).
    pub word_clock_single_speed: bool,
    /// UC reference codes from `0x17` bits 6–11.
    pub line_out_ref: u16,
    pub line_in_ref: u16,
    pub phones_ref: u16,
    pub phantom: [bool; 2],
    pub pad: [bool; 2],
    pub instrument: [bool; 2],
    /// UCX input Level for inputs 3/4.
    pub input_level: [Option<InputLevel>; 4],
    /// UCX AutoSet for inputs 1–4.
    pub input_autoset: [bool; 4],
    /// UCX Line In 5–8 reference (`0x0407`).
    pub input_ref_58: Option<u16>,
    /// UCX output reference codes, indexed by hardware output channel.
    pub output_ref: Vec<(usize, u16)>,
    pub input_gain: Vec<(usize, u32)>,
    pub output_volume: Vec<(usize, f32)>,
}

impl ReadableState {
    /// Settings-snapshot startup-dialog differences: the
    /// document-carried device settings only — the `0x17` switches and
    /// references. The `0x10`
    /// options fields (clock, optical, S/PDIF, word clock) are
    /// device-owned, never carried in TCS-state, and are reconciled by
    /// the open-time read-back instead of a choice. Gain and output
    /// levels are live-only events, excluded likewise. `0x17` bits
    /// 12–15 are unknown device settings: never compared.
    pub fn device_setting_differences(&self, scene: &Scene) -> Vec<String> {
        let mut out = Vec::new();
        if self.from_word_dump {
            return out;
        }
        for i in 0..2 {
            if let Some(input) = scene.inputs.get(i) {
                if self.phantom[i] != input.phantom {
                    out.push(format!(
                        "AN{} 48 V: device {}, TotalControl {}",
                        i + 1,
                        self.phantom[i],
                        input.phantom
                    ));
                }
            }
        }
        for (slot, i) in (2..4).enumerate() {
            if let Some(input) = scene.inputs.get(i) {
                if self.pad[slot] != input.pad {
                    out.push(format!(
                        "AN{} PAD: device {}, TotalControl {}",
                        i + 1,
                        self.pad[slot],
                        input.pad
                    ));
                }
                if self.instrument[slot] != input.instrument {
                    out.push(format!(
                        "AN{} Inst: device {}, TotalControl {}",
                        i + 1,
                        self.instrument[slot],
                        input.instrument
                    ));
                }
            }
        }
        if self.line_out_ref != scene.settings.line_out_ref {
            out.push(format!(
                "Line Out reference: device {}, TotalControl {}",
                line_out_ref_name(self.line_out_ref),
                line_out_ref_name(scene.settings.line_out_ref)
            ));
        }
        if self.line_in_ref != scene.settings.line_in_ref {
            out.push(format!(
                "Line In reference: device {}, TotalControl {}",
                line_in_ref_name(self.line_in_ref),
                line_in_ref_name(scene.settings.line_in_ref)
            ));
        }
        if self.phones_ref != scene.settings.phones_ref {
            out.push(format!(
                "Phones reference: device {}, TotalControl {}",
                phones_ref_name(self.phones_ref),
                phones_ref_name(scene.settings.phones_ref)
            ));
        }
        out
    }

    /// Parameters whose readable device value differs from `scene`.
    pub fn differences(&self, scene: &Scene) -> Vec<String> {
        let mut out = Vec::new();
        if !self.from_word_dump {
            if !self.clock_source.is_empty() && self.clock_source != scene.settings.clock_source {
                out.push(format!(
                    "Clock source: device {}, TotalControl {}",
                    self.clock_source, scene.settings.clock_source
                ));
            }
            if self.optical_out_spdif != scene.settings.optical_out_spdif {
                out.push(format!(
                    "Optical output: device {}, TotalControl {}",
                    if self.optical_out_spdif {
                        "SPDIF"
                    } else {
                        "ADAT"
                    },
                    if scene.settings.optical_out_spdif {
                        "SPDIF"
                    } else {
                        "ADAT"
                    }
                ));
            }
            if self.spdif_professional != scene.settings.spdif_professional {
                out.push(format!(
                    "SPDIF format: device {}, TotalControl {}",
                    if self.spdif_professional {
                        "professional"
                    } else {
                        "consumer"
                    },
                    if scene.settings.spdif_professional {
                        "professional"
                    } else {
                        "consumer"
                    }
                ));
            }
            out.extend(self.device_setting_differences(scene));
        }
        if !self.from_word_dump || self.dump_ready {
            for &(idx, gain) in &self.input_gain {
                if let Some(input) = scene.inputs.get(idx) {
                    if input.gain != Some(gain) {
                        let (dev, ours) = if idx < 2 {
                            (
                                format!("{gain} dB"),
                                format!("{} dB", input.gain.unwrap_or(0)),
                            )
                        } else {
                            (
                                format!("{:.1} dB", gain as f32 / 2.0),
                                format!("{:.1} dB", input.gain.unwrap_or(0) as f32 / 2.0),
                            )
                        };
                        out.push(format!(
                            "AN{} gain: device {dev}, TotalControl {ours}",
                            idx + 1
                        ));
                    }
                }
            }
        }
        if self.from_word_dump && self.dump_ready {
            for i in 0..2 {
                if let Some(input) = scene.inputs.get(i) {
                    if self.phantom[i] != input.phantom {
                        out.push(format!(
                            "AN{} 48 V: device {}, TotalControl {}",
                            i + 1,
                            self.phantom[i],
                            input.phantom
                        ));
                    }
                }
            }
            for (slot, i) in (2..4).enumerate() {
                if let Some(input) = scene.inputs.get(i) {
                    if self.instrument[slot] != input.instrument {
                        out.push(format!(
                            "AN{} Inst: device {}, TotalControl {}",
                            i + 1,
                            self.instrument[slot],
                            input.instrument
                        ));
                    }
                    if let Some(level) = self.input_level[i] {
                        if input.level != Some(level) {
                            out.push(format!(
                                "AN{} Level: device {}, TotalControl {}",
                                i + 1,
                                level.label(),
                                input.level.map(InputLevel::label).unwrap_or("-")
                            ));
                        }
                    }
                }
            }
            for (i, input) in scene.inputs.iter().enumerate().take(4) {
                if self.input_autoset[i] != input.autoset {
                    out.push(format!(
                        "AN{} AutoSet: device {}, TotalControl {}",
                        i + 1,
                        self.input_autoset[i],
                        input.autoset
                    ));
                }
            }
            if let Some(code) = self.input_ref_58 {
                if code != scene.settings.line_in_ref_58 {
                    out.push(format!(
                        "Line In 5-8 reference: device {code}, TotalControl {}",
                        scene.settings.line_in_ref_58
                    ));
                }
            }
            for &(idx, code) in &self.output_ref {
                if idx % 2 != 0 {
                    continue;
                }
                let expected = match idx / 2 {
                    0 => Some(scene.settings.phones_ref),
                    1..=3 => Some(scene.settings.line_out_ref),
                    _ => None,
                };
                if let Some(expected) = expected {
                    if code != expected {
                        out.push(format!(
                            "{} reference: device {code}, TotalControl {expected}",
                            scene
                                .outputs
                                .get(idx)
                                .map(|o| o.name.as_str())
                                .unwrap_or("output")
                        ));
                    }
                }
            }
        }
        for &(idx, volume) in &self.output_volume {
            if let Some(output) = scene.outputs.get(idx) {
                let dev_db = linear_db(volume);
                let ours_db = linear_db(output.volume);
                // Cell level tolerance: factor 10 scaled by 0.01 against
                // RME's 0.006 threshold, so 0.06 dB is silent.
                if (dev_db - ours_db).abs() > 0.06 {
                    out.push(format!(
                        "{} volume: device {dev_db:.1} dB, TotalControl {ours_db:.1} dB",
                        output.name
                    ));
                }
            }
        }
        out
    }
}

fn line_out_ref_name(code: u16) -> String {
    match code {
        1 => "-10 dBV".into(),
        2 => "Hi Gain".into(),
        3 => "+4 dBu".into(),
        other => format!("code {other}"),
    }
}

fn line_in_ref_name(code: u16) -> String {
    match code {
        0 => "Lo Gain".into(),
        1 => "+4 dBu".into(),
        3 => "-10 dBV".into(),
        other => format!("code {other}"),
    }
}

fn phones_ref_name(code: u16) -> String {
    match code {
        1 => "Hi Gain".into(),
        2 => "-10 dBV".into(),
        3 => "+4 dBu".into(),
        other => format!("code {other}"),
    }
}

fn linear_db(v: f32) -> f32 {
    if v <= 0.0 {
        -120.0
    } else {
        20.0 * v.log10()
    }
}

fn pan_split(volume: f32, pan: i8) -> (f32, f32) {
    let v = volume.clamp(0.0, 2.0);
    let p = pan.clamp(-100, 100) as f32 / 100.0;
    let l = v * if p > 0.0 { 1.0 - p } else { 1.0 };
    let r = v * if p < 0.0 { 1.0 + p } else { 1.0 };
    (l, r)
}

/// Equal-power pan for a mono source into a stereo bus (GUI spec: -3 dB at
/// centre).  The balance law above is for a stereo source, where centre is
/// 0 dB per side.
fn pan_split_equal_power(volume: f32, pan: i8) -> (f32, f32) {
    let v = volume.clamp(0.0, 2.0);
    let theta = (pan.clamp(-100, 100) as f32 / 100.0 + 1.0) * std::f32::consts::FRAC_PI_4;
    (v * theta.cos(), v * theta.sin())
}

/// The 2x2 coefficients for one stereo pair: `[L→L, R→L, L→R, R→R]`.
/// Width is a linear crossfade: width 1.0 keeps the sides, 0.0 sends the
/// half-sum to both sides and -1.0 swaps them. MS Proc applies the mid/side
/// encoder before the same crossfade. Shared by the UC and UCX writers.
pub(crate) fn width_ms_coefficients(gl: f32, gr: f32, width: f32, ms_proc: bool) -> [f32; 4] {
    let width = width.clamp(-1.0, 1.0);
    if ms_proc {
        [
            gl * 0.5,
            gr * width * 0.5,
            gl * 0.5,
            -gr * width * 0.5,
        ]
    } else {
        let a = (1.0 + width) * 0.5;
        let b = (1.0 - width) * 0.5;
        [gl * a, gr * b, gl * b, gr * a]
    }
}

/// Rate index table used by the `0x11` state word and its per-input
/// fields: the one shared status-word table.
const STATE_RATE_MAP: [u32; 12] = crate::device::STATUS_RATE_TABLE;

/// A Fireface UC or UCX opened over the kernel hwdep transport.
pub struct Fireface {
    transport: Arc<Mutex<Box<dyn ControlTransport>>>,
    info: DeviceInfo,
    /// Register `0x1c` hardware-revision word, read once at open.
    hw_revision: Option<u32>,
    model: Model,
    profile: &'static crate::profile::DeviceProfile,
    inputs: Vec<InputChannel>,
    playbacks: Vec<PlaybackChannel>,
    outputs: Vec<OutputChannel>,
    settings: DeviceSettings,
    muted: HashSet<ChannelId>,
    soloed: HashSet<ChannelId>,
    /// Solo state scoped to one output pair (submix): `(channel, pair)`.
    soloed_at: HashSet<(ChannelId, usize)>,
    /// Matrix cells silenced by an enabled mute group, keyed by source
    /// channel and physical matrix block.  The stored send level is kept;
    /// this is the effective-send override.
    cell_mutes: HashSet<(ChannelId, usize)>,
    /// Saved volumes/pans for a muted input or playback, by submix pair.
    mute_saved: HashMap<ChannelId, (Vec<f32>, Vec<i8>)>,
    /// Saved output fader while the output is muted.
    output_mute_saved: HashMap<usize, f32>,
    /// FX-return levels saved while Control Room Mute FX is engaged.
    mute_fx_saved: Option<Vec<(usize, f32)>>,
    /// Target pairs and FX-return levels saved while External Input is
    /// engaged.  The matrix itself is restored from the channel model.
    external_input_saved: Option<(Vec<usize>, Vec<(usize, f32)>)>,
    /// Cue target pair and its FX-return levels while PFL is active.
    pfl_saved: Option<(usize, Vec<(usize, f32)>)>,
    pfl_active: HashSet<ChannelId>,
    pfl_target: Option<usize>,
    pfl_mode: bool,
    pfl_exclusive: bool,
    /// Cued output pair, its target pair, and the target FX-return levels
    /// saved while Cue is active.
    cue_state: Option<(usize, usize, Vec<(usize, f32)>)>,
    /// Set by the shared mixer backend while it owns the Main/MainB output
    /// fader cross-write law, so the device setters do not couple a second
    /// time.
    output_fader_coupling_suppressed: bool,
    /// Speaker pairs and their saved levels while control-room Dim is
    /// engaged.  RME's Dim attenuates the monitor speakers (Main and
    /// Speaker B), not the Phones outputs.
    dim_saved: Vec<(usize, f32, f32)>,
    /// Attenuation applied by the current control-room Dim.
    dim_amount_db: f32,
    /// Speaker B follows Main Out level changes.
    speaker_b_linked: bool,
    /// While true, `set_volume` does not gang Main and Speaker B. Bulk writes
    /// (scene restore, Dim, Recall) set the pair levels themselves and must
    /// not be re-coupled.
    speaker_b_coupling_suppressed: bool,
    /// UC matrix cells saved by a Control Room runtime action.  The UC uses
    /// direct `0x12` cells instead of the UCX register/FX-return shape.
    uc_monitor_saved: Option<Vec<(usize, usize, f32)>>,
    /// The first heartbeat of the current session followed a phase that the
    /// driver could not anchor (fresh probe or failed drain).
    uc_meter_phase_lost: bool,
    /// Register words replaced by the current Talkback activation, in write
    /// order.  Restored when Talkback is released.
    talkback_saved: Option<Vec<(u16, u16)>>,
    talkback_active: bool,
    talkback_config: TalkbackConfig,
    /// Shared ProgramKeys state for remote-control execution
    /// (SimpleARC `0x3f03` / forwarded ARC USB `0x3f06`).  This backend
    /// only decodes its wire words; execution lives in
    /// [`crate::program_keys`].
    program_keys: crate::program_keys::ProgramKeys,
    /// UCX per-channel processing (inputs and outputs).  Output settings are
    /// kept for the protocol-complete scene model; the current RmeDevice
    /// trait only exposes input EQ.
    input_settings: Vec<ChannelSettings>,
    #[allow(dead_code)]
    output_settings: Vec<ChannelSettings>,
    /// Playback stereo image (phase per side, width) for the UCX matrix.
    #[allow(dead_code)]
    playback_phase: Vec<[bool; 2]>,
    playback_width: Vec<i16>,
    /// Latest decoded UCX meters.
    meters: MeterBank,
    /// Latest decoded UC meter page.
    uc_meters: UcMeterBank,
    /// First four UC/UCX preamps: gain is in `inputs[i].gain`, Hi-Z in
    /// `inputs[i].instrument`, AutoSet has no UI yet.
    #[allow(dead_code)]
    autoset: [bool; 4],
    /// UC channels whose gain/volume were reported by the front panel
    /// since the driver last started.  These are the only input-gain and
    /// output-volume values that can be compared at open.
    device_input_gain: HashMap<usize, u32>,
    device_output_volume: HashMap<usize, f32>,
    /// Raw words from the last requested UCX state dump.
    state_words: HashMap<u16, u16>,
    /// Pre-connect snapshot once the startup dump completes.
    pre_connect_words: HashMap<u16, u16>,
    /// Last matrix word sent per cell this session, keyed by register
    /// (UCX) or mixer index with the top bit set (UC).  TotalMix
    /// flushes routing cells dirty-flagged: a cell is sent only when
    /// its computed word changed, and the first send in a session
    /// always emits (`decode-pair-matrix-flush-law.c`).  Pair writers
    /// expand width/MS to the full 2x2 and rely on this cache to
    /// suppress unchanged cells, so a transition to silence still
    /// emits its zero words once instead of being skipped wholesale.
    sent_matrix_words: Mutex<HashMap<u32, u16>>,
    /// The decoded startup dump: the intermediate between the raw
    /// received stream and the populated data model.
    startup_dump_decoded: Option<super::dump::DecodedDump>,
    /// At connect, leave an output state word untouched when the
    /// pre-connect dump already holds the scene value.  TotalMix writes
    /// only changed levels and routing during its restore; the mode words
    /// are the exception and are always written.
    skip_unchanged_output_state: bool,
    startup_dump_pending: bool,
    startup_dump_started: Instant,
    /// Distinct-word count at the previous poll, and how many
    /// consecutive polls have added no new address. The live stream
    /// (heartbeat echo, status repeats) keeps sending words after
    /// the dump, so completion keys on the count stopping, not on
    /// the stream going quiet.
    startup_dump_last_len: usize,
    startup_dump_stable_polls: u32,
    /// The profile-class words of the pending dump. Completion is
    /// decided by these and by drained-batch stability, never by
    /// elapsed time.
    startup_dump_spec: Option<crate::profile::WordDumpSpec>,
    /// The pending packed-class capture, verbatim and in arrival
    /// order. Matrix level and pan words share an address, so the
    /// unpacked word map alone cannot replay them; the raw stream
    /// is retained for the packed decoder at finish.
    startup_dump_raw: Vec<u32>,
    /// Load a scene into the model without issuing device writes.
    dry_run: bool,
    /// UCX IF1 heartbeat sequence and next refresh time.  Without this the
    /// unit does not stream live state deltas such as the Phones knob.
    ucx_heartbeat: u16,
    ucx_heartbeat_due: Instant,
    /// During the first moments after connect the unit can still deliver
    /// `0x8b` output-volume events for a front-panel move made while TotalControl
    /// was not running.  TotalMix's connect write wins over those stale
    /// events; ignore them until the host scene has been reapplied.
    ignore_output_until: Option<Instant>,
    /// Mono matrix cells that the per-pair model cannot express. Key is
    /// `(source 0..35, output block 0..17)`; 18..35 are software playbacks.
    matrix_overrides: HashMap<(usize, usize), f32>,
    /// Stored (pre-staging) volumes of one input pair send while
    /// `write_input_send` stages the solo/mute-effective volumes for
    /// the matrix write: `(base, pair, base volume, other volume)`.
    /// The UCX fader-record words carry the stored levels — the unit
    /// mirrors them into the stand-alone input-mix record the startup
    /// comparison reads — while the matrix coefficients carry the
    /// effective levels.
    staged_record_volumes: Option<(usize, usize, f32, f32)>,
    /// Pairs a source is actively routed to: `(source 0..35, pair)`.
    /// A matrix cell reports a level only for an active send; a source
    /// fader value in a submix the source is not routed into must not
    /// appear in that submix's column.
    routed_pairs: HashSet<(usize, usize)>,
    /// UCX IF1 words collected during one scene apply.  `Some` while a
    /// batch is open; `write_word`/`write_words` then append instead of
    /// sending one USB transfer per register.  `vendor_out`/`vendor_in`
    /// flush it first, so control transfers keep their original order.
    write_batch: Arc<Mutex<Option<Vec<BatchOp>>>>,
    /// IF1 writer for a real unit.  Live writes are queued here so the UI
    /// thread never sleeps through the device's burst pacing.
    async_writer: Option<Arc<AsyncWriter>>,
    /// Last read UCX `0x11` status word and when it was read. The
    /// engine-status path derives the device rate and the input sync from
    /// this one word often; a fresh blocking USB read each time would sleep
    /// behind a queued write burst. Serve a recent word and refresh only
    /// when no write is pending.
    status_word_cache: Mutex<Option<(Instant, Option<u32>)>>,
}

/// Flushes the open UCX scene batch when `apply_scene` returns early.
/// It holds its own handles into the device, so it does not borrow `self`
/// across the mutable scene update.
struct WriteBatchGuard {
    transport: Arc<Mutex<Box<dyn ControlTransport>>>,
    batch: Arc<Mutex<Option<Vec<BatchOp>>>>,
    /// Real-unit writer.  `None` in tests and on the UC, where writes are
    /// synchronous.
    writer: Option<Arc<AsyncWriter>>,
    /// Only the guard that opened the batch flushes and clears it.  Nested
    /// guards (a live control change inside `apply_scene`, or one setter
    /// calling another) leave the outer batch open.
    owns: bool,
    active: bool,
}

impl WriteBatchGuard {
    fn flush(&self) -> Result<(), Error> {
        let ops = {
            let mut slot = self.batch.lock().unwrap();
            match slot.as_mut() {
                Some(batch) => std::mem::take(batch),
                None => return Ok(()),
            }
        };
        if ops.is_empty() {
            return Ok(());
        }
        match &self.writer {
            Some(writer) => writer.send_batch(ops),
            None => super::control_worker::exec_batch_inline(&self.transport, &ops),
        }
    }

    /// Wait until the writer has sent everything queued so far.
    #[cfg(test)]
    fn wait(&self) -> Result<(), Error> {
        match &self.writer {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }

    /// Queue the batch.  Live controls and scene applies return here;
    /// the worker paces the transfer off the service thread.
    fn finish(mut self) -> Result<(), Error> {
        self.active = false;
        if !self.owns {
            return Ok(());
        }
        let result = self.flush();
        *self.batch.lock().unwrap() = None;
        result
    }
}

impl Drop for WriteBatchGuard {
    fn drop(&mut self) {
        if !self.active || !self.owns {
            return;
        }
        if let Err(e) = self.flush() {
            log::warn!("Flushing the coalesced IF1 scene failed: {e:?}");
        }
        *self.batch.lock().unwrap() = None;
    }
}

/// Close a live-write batch, preferring the caller's own error when the
/// setter failed part-way through.
fn finish_live_batch<T>(
    batch: Option<WriteBatchGuard>,
    result: Result<T, Error>,
) -> Result<T, Error> {
    match batch {
        Some(batch) => {
            let flushed = batch.finish();
            match result {
                Ok(value) => {
                    flushed?;
                    Ok(value)
                }
                Err(e) => {
                    if let Err(flush_err) = flushed {
                        log::warn!("Flushing a live IF1 change failed: {flush_err:?}");
                    }
                    Err(e)
                }
            }
        }
        None => result,
    }
}

impl Fireface {
    /// Open the first Fireface found through the hwdep ABI.
    pub fn open() -> Result<Self, Error> {
        Self::open_model(None)
    }

    pub fn open_uc() -> Result<Self, Error> {
        Self::open_model(Some(Model::Uc))
    }

    pub fn open_ucx() -> Result<Self, Error> {
        Self::open_model(Some(Model::Ucx))
    }

    pub fn open_model(model: Option<Model>) -> Result<Self, Error> {
        for found in hwdep::enumerate() {
            let Some(info) = DeviceInfo::from_abi(found.card, found.info) else {
                continue;
            };
            if model.is_some_and(|m| m != info.model) {
                continue;
            }
            let hw = Hwdep::open(found.card)?;
            let transport = HwdepTransport::new(hw, info.clone());
            return Self::from_transport_async(Box::new(transport), info);
        }
        Err(Error::DeviceNotFound {
            model: model
                .map(|m| m.name().to_string())
                .unwrap_or_else(|| "Fireface".into()),
        })
    }

    pub fn open_card(card: i32) -> Result<Self, Error> {
        let hw = Hwdep::open(card)?;
        let info = DeviceInfo::from_abi(card, hw.info()?).ok_or_else(|| Error::DeviceNotFound {
            model: format!("card {card}"),
        })?;
        let transport = HwdepTransport::new(hw, info.clone());
        Self::from_transport_async(Box::new(transport), info)
    }

    /// Open the unit with this stable identity, not just the first unit of
    /// its model.  Used by the GUI for selection and reconnect; a missing
    /// serial falls back to the first matching model.
    pub fn open_identity(identity: &DeviceIdentity) -> Result<Self, Error> {
        for found in hwdep::enumerate() {
            let Some(info) = DeviceInfo::from_abi(found.card, found.info) else {
                continue;
            };
            if info.model != identity.model {
                continue;
            }
            if !identity.serial.is_empty() && info.serial != identity.serial {
                continue;
            }
            let hw = Hwdep::open(found.card)?;
            let transport = HwdepTransport::new(hw, info.clone());
            return Self::from_transport_async(Box::new(transport), info);
        }
        Err(Error::DeviceNotFound {
            model: identity.model.name().to_string(),
        })
    }

    pub fn identity(&self) -> DeviceIdentity {
        self.info.identity()
    }

    /// List every hwdep-visible Fireface without opening a mixer.
    pub fn enumerate() -> Vec<DeviceInfo> {
        hwdep::enumerate()
            .into_iter()
            .filter_map(|d| DeviceInfo::from_abi(d.card, d.info))
            .collect()
    }

    /// Like [`enumerate`] but includes ABI-incompatible units (present but
    /// unusable) so the selector can show them with a warning.
    pub fn enumerate_all() -> Vec<DeviceInfo> {
        hwdep::enumerate_all()
            .into_iter()
            .filter_map(|d| DeviceInfo::from_abi(d.card, d.info))
            .collect()
    }

    #[cfg(test)]
    fn from_transport(
        transport: Box<dyn ControlTransport>,
        info: DeviceInfo,
    ) -> Result<Self, Error> {
        Self::from_transport_with_writer(transport, info, false)
    }

    /// Driver-side transport health, when the hwdep transport is in use.
    pub fn transport_counters(&self) -> Option<HwdepCounters> {
        self.transport.lock().ok().and_then(|t| t.counters())
    }

    /// The server-free idle device-rate write (the JACK / direct-ALSA pro
    /// path). Sets the device clock while no owner holds the PCM; the driver
    /// adopts, commits and confirms the rate, and arms the scene reapply.
    /// Returns the confirmed device rate. An owner holding the PCM surfaces
    /// as an I/O error (`EBUSY`); a backend without the command is
    /// `Unsupported`.
    pub fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        let confirmed = {
            let t = self.transport.lock().unwrap();
            match t.set_rate_idle(rate) {
                Some(res) => res?,
                None => {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "the backend has no idle device-rate write",
                    )));
                }
            }
        };
        /* Store the confirmed rate, not the requested one: the
         * readback is the fact, the request is only intent. */
        self.settings.sample_rate = confirmed;
        Ok(confirmed)
    }

    /// The rate the unit reports for its active clock source, read from the
    /// state word (EP0 IN request `0x11`). On internal clock this is the
    /// device's own clock setting; slaved to an external source it is the
    /// rate detected at that input. Distinct from the host graph rate.
    /// The cached UCX `0x11` status word. The device rate and the input
    /// sync both decode from this one word. The engine-status path reads it
    /// often; a fresh blocking USB read each time sleeps behind a queued
    /// write burst (a scene load or an undo/redo replay) while the backend
    /// lock is held, stalling every other backend operation. Serve a recent
    /// word; refresh only when no write is pending, at most once per TTL.
    /// The word is a slowly-changing device fact, so a cached value is
    /// correct here.
    fn status_word(&self) -> Option<u32> {
        const STATUS_CACHE_TTL: Duration = Duration::from_millis(1000);
        let cached = *self.status_word_cache.lock().unwrap();
        if let Some((at, word)) = cached {
            if at.elapsed() < STATUS_CACHE_TTL {
                return word;
            }
            let write_pending = self
                .async_writer
                .as_ref()
                .map_or(false, |writer| writer.has_pending());
            if write_pending {
                return word;
            }
        }
        let word = self
            .vendor_in(protocol::req::STATUS, 0, 0, 4)
            .ok()
            .filter(|d| d.len() >= 4)
            .map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        *self.status_word_cache.lock().unwrap() = Some((Instant::now(), word));
        word
    }

    pub fn device_rate(&self) -> Option<u32> {
        let word = self.status_word()?;
        Self::decode_state_word_rate(&word.to_le_bytes())
    }

    /// Decode the active-source rate from the four-byte `0x11` state word
    /// (UC spec §9.1, UCX spec §11.7). The clock source sits in bits 9–11;
    /// each source carries its own rate-index field, all indexing the same
    /// nine-rate table. The internal-clock top-byte decode is hardware
    /// verified. The external-source field decode follows the spec layout
    /// and is not yet hardware verified (spec open item "External-clock rate
    /// decode"). The word-clock single-speed nuance (options bit 6 forces
    /// the internal-style decode) is unverified; the field decode is used
    /// as-is.
    fn decode_state_word_rate(d: &[u8]) -> Option<u32> {
        if d.len() < 4 {
            return None;
        }
        let word = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        let internal = || STATE_RATE_MAP.get(d[3] as usize).copied();
        let index = match (word >> 9) & 7 {
            1 => (word >> 12) & 0xF, // SPDIF coax clock
            2 => (word >> 16) & 0xF, // optical clock
            3 => (word >> 20) & 0xF, // word clock
            _ => return internal(),  // internal (7) or unknown source
        };
        STATE_RATE_MAP
            .get(index as usize)
            .copied()
            .or_else(internal)
    }

    /// The lock, sync and detected rate of each digital input, read from the
    /// `0x11` state word.  The UC uses a different status layout; its
    /// inputs are not reported here.
    pub fn input_sync_status(&self) -> Vec<InputSyncState> {
        if self.model != Model::Ucx {
            return Vec::new();
        }
        match self.status_word() {
            Some(word) => Self::decode_ucx_input_sync(word),
            None => Vec::new(),
        }
    }

    /// Decode the per-input fields of the UCX `0x11` status word:
    /// lock bit 0 is S/PDIF coax, bit 1 optical, bit 2 word clock.
    fn decode_ucx_input_sync(word: u32) -> Vec<InputSyncState> {
        crate::device::decode_status_inputs(
            word,
            &[
                (SyncInput::SpdifCoax, 0),
                (SyncInput::Optical, 1),
                (SyncInput::WordClock, 2),
            ],
        )
    }

    fn from_transport_async(
        transport: Box<dyn ControlTransport>,
        info: DeviceInfo,
    ) -> Result<Self, Error> {
        Self::from_transport_with_writer(transport, info, true)
    }

    fn from_transport_with_writer(
        transport: Box<dyn ControlTransport>,
        info: DeviceInfo,
        async_writer: bool,
    ) -> Result<Self, Error> {
        info.check_requirements();
        let model = info.model;
        log::info!(
            "opened {} as {} (model {:?}, ISO {})",
            info.name,
            info.personality.label(),
            model,
            info.iso
        );
        let profile = super::models::profile_for_personality(info.personality);
        let mut inputs = profile.build_inputs();
        let playbacks = profile.build_playbacks();
        let mut outputs = profile.build_outputs();

        for (i, input) in inputs.iter_mut().enumerate() {
            // The UC/UCX instrument inputs have a gain preamp and the
            // model-specific pad/level switches.  They have no separate
            // sensitivity switch; that control belongs to another backend.
            input.sensitivity = None;
            match model {
                Model::Uc => {
                    if i < 4 {
                        input.gain = Some(0);
                        // Inputs 3/4 use half-dB steps; the model stores
                        // the raw 0..36 value the UI already displays as
                        // 0.0..18.0 dB.
                        input.gain_max = Some(if i < 2 { 65 } else { 36 });
                    }
                    if i < 2 {
                        input.has_pad = false;
                    } else if i < 4 {
                        input.has_pad = true;
                        input.has_instrument = true;
                    }
                }
                Model::Ucx => {
                    if i < 4 {
                        input.gain = Some(0);
                        // The wire value is 0.1 dB for every front input.
                        // AN1/2 reach 65 dB in 1 dB steps; AN3/4 reach
                        // 12 dB in 0.5 dB steps, stored as raw half-dB
                        // units (0..24) like the UC.
                        input.gain_max = Some(if i < 2 { 65 } else { 24 });
                    }
                    if i == 2 || i == 3 {
                        input.has_instrument = true;
                        // Measured baseline after restore: NN08 = 1 (+4 dBu).
                        input.level = Some(InputLevel::Plus4dBu);
                        input.ref_level = 1;
                    }
                    // UCX has Dynamics + Auto Level on every hardware input.
                    input.dynamics = Some(Dynamics::default());
                    input.eq = Some(InputEq::default());
                }
            }
        }
        if model == Model::Ucx {
            // TotalMix FX exposes EQ/low cut and dynamics on every hardware
            // output too.
            for output in outputs.iter_mut() {
                output.eq = Some(InputEq::default());
                output.dynamics = Some(Dynamics::default());
            }
        }

        let mut settings = Scene::new("").settings;
        settings.clock_sources = profile
            .clock_sources
            .iter()
            .map(|source| (*source).to_string())
            .collect();
        settings.sample_rate = if info.rate > 0 { info.rate } else { 48_000 };
        if model == Model::Ucx {
            settings.reverb = Some(Reverb::default());
            settings.echo = Some(Echo::default());
        }
        // The analog inputs 1-4 are mono; keep the first two pairs unlinked
        // until the device state says otherwise.
        settings.input_link = false;
        settings.input_pair_link = vec![false, false];

        let input_settings = vec![ChannelSettings::default(); info.inputs.max(18)];
        let output_settings = vec![ChannelSettings::default(); info.outputs.max(18)];
        let playback_phase = vec![[false, false]; playbacks.len()];
        let playback_width = vec![100; playbacks.len()];

        let mut dev = Self {
            transport: Arc::new(Mutex::new(transport)),
            info,
            hw_revision: None,
            model,
            profile,
            inputs,
            playbacks,
            outputs,
            settings,
            muted: HashSet::new(),
            soloed: HashSet::new(),
            soloed_at: HashSet::new(),
            cell_mutes: HashSet::new(),
            mute_saved: HashMap::new(),
            output_mute_saved: HashMap::new(),
            mute_fx_saved: None,
            external_input_saved: None,
            pfl_saved: None,
            pfl_active: HashSet::new(),
            pfl_target: None,
            pfl_mode: false,
            pfl_exclusive: false,
            output_fader_coupling_suppressed: false,
            cue_state: None,
            dim_saved: Vec::new(),
            dim_amount_db: -20.0,
            speaker_b_linked: false,
            speaker_b_coupling_suppressed: false,
            uc_monitor_saved: None,
            uc_meter_phase_lost: false,
            talkback_saved: None,
            talkback_active: false,
            talkback_config: TalkbackConfig::default(),
            program_keys: crate::program_keys::ProgramKeys::default(),
            input_settings,
            output_settings,
            playback_phase,
            playback_width,
            meters: MeterBank::default(),
            uc_meters: UcMeterBank::default(),
            autoset: [false; 4],
            device_input_gain: HashMap::new(),
            device_output_volume: HashMap::new(),
            state_words: HashMap::new(),
            pre_connect_words: HashMap::new(),
            sent_matrix_words: Mutex::new(HashMap::new()),
            startup_dump_decoded: None,
            skip_unchanged_output_state: false,
            startup_dump_pending: false,
            startup_dump_started: Instant::now(),
            startup_dump_last_len: 0,
            startup_dump_stable_polls: 0,
            startup_dump_spec: None,
            startup_dump_raw: Vec::new(),
            dry_run: false,
            ucx_heartbeat: 0,
            ucx_heartbeat_due: Instant::now(),
            ignore_output_until: None,
            matrix_overrides: HashMap::new(),
            staged_record_volumes: None,
            routed_pairs: HashSet::new(),
            write_batch: Arc::new(Mutex::new(None)),
            async_writer: None,
            status_word_cache: Mutex::new(None),
        };
        if let Ok(data) = dev.vendor_in(protocol::req::REVISION, 0, 0, 4) {
            dev.hw_revision = crate::device::decode_revision_word(&data);
        }
        if async_writer {
            dev.async_writer = AsyncWriter::new(Arc::new(Mutex::new(Box::new(TransportSink(
                Arc::clone(&dev.transport),
            )))))
            .map(Arc::new);
        }

        if model == Model::Uc {
            dev.read_uc_levels();
            dev.read_uc_settings();
            // Pick up front-panel changes queued while TotalControl was closed.
            dev.drain_events();
        }
        if model == Model::Ucx {
            // Read the options word so a connect does not write termination
            // (and the other options) off over the unit's live state.
            dev.read_ucx_settings();
        }
        Ok(dev)
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn personality(&self) -> Personality {
        self.info.personality
    }

    /// True when the first heartbeat of the current session could not be
    /// anchored to a known device phase.  The meters then still alternate,
    /// but the two halves may be swapped until the next device power-up.
    pub fn meter_phase_unverified(&self) -> bool {
        self.uc_meter_phase_lost
    }

    pub fn profile(&self) -> &'static crate::profile::DeviceProfile {
        self.profile
    }

    /// ALSA card id for the card that owns this hwdep node.
    pub fn card_id(&self) -> String {
        let path = format!("/sys/class/sound/card{}/id", self.info.card);
        if let Ok(id) = std::fs::read_to_string(&path) {
            let id = id.trim();
            if !id.is_empty() {
                return id.to_string();
            }
        }
        match self.model {
            Model::Uc => "FirefaceUC".to_string(),
            Model::Ucx => "FirefaceUCX".to_string(),
        }
    }

    /// Ignore output-volume status events for a short connect window.
    ///
    /// The UC can deliver a `0x8b` for a front-panel move made while TotalControl
    /// was not running after `begin_metering()` has started the engine.  If
    /// that event were applied, it would overwrite the host scene in the
    /// model and then the autosave would persist the device value.  TotalMix
    /// treats its connect write as authoritative; do the same until the
    /// startup scene has been reapplied.
    pub fn suppress_front_panel_for(&mut self, duration: Duration) {
        self.ignore_output_until = Some(Instant::now() + duration);
    }

    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn is_uc(&self) -> bool {
        self.model == Model::Uc
    }

    fn output_order(&self) -> &'static [usize] {
        self.profile.output_order()
    }

    fn transport(&self) -> std::sync::MutexGuard<'_, Box<dyn ControlTransport>> {
        self.transport.lock().unwrap()
    }

    fn vendor_out(&self, req: u8, value: u16, index: u16) -> Result<(), Error> {
        if self.dry_run {
            return Ok(());
        }
        // Inside an open batch the vendor write keeps its place in the
        // ordered stream; outside one, the worker executes queued words
        // before this request (F2 ordering).
        if self.queue_vendor(req, value, index) {
            return Ok(());
        }
        self.flush_write_batch()?;
        match &self.async_writer {
            Some(writer) => writer.send_vendor(req, Direction::Out, value, index, &[]),
            None => self
                .transport()
                .vendor(req, Direction::Out, value, index, &[])
                .map(|_| ()),
        }
    }

    fn vendor_in(&self, req: u8, value: u16, index: u16, len: usize) -> Result<Vec<u8>, Error> {
        self.flush_write_batch()?;
        match &self.async_writer {
            Some(writer) => {
                writer.request_vendor(req, Direction::In, value, index, &vec![0u8; len])
            }
            None => self
                .transport()
                .vendor(req, Direction::In, value, index, &vec![0u8; len]),
        }
    }

    fn write_word(&self, addr: u16, value: u16) -> Result<(), Error> {
        if self.dry_run {
            return Ok(());
        }
        if self.model == Model::Ucx {
            if self.queue_words(&[(addr, value)]) {
                return Ok(());
            }
            return self.send_or_queue(&[(addr, value)]);
        }
        let result = self.send_or_queue(&[(addr, value)]);
        if let Err(e) = &result {
            log::warn!("IF1 word write 0x{addr:04x}=0x{value:04x} failed: {e:?}");
        }
        result
    }

    /// Write one fader record: the level and the pan are two ordered words
    /// on the same address and must not coalesce.
    fn write_fader_record(&self, addr: u16, level: u16, pan: u16) -> Result<(), Error> {
        if self.dry_run {
            return Ok(());
        }
        if self.model == Model::Ucx && self.queue_fader(addr, level, pan) {
            return Ok(());
        }
        // The level and pan share one address, so they must reach the
        // control-I/O worker as one ordered record.  Sending them as two
        // plain words would coalesce them and drop the level.
        if let Some(writer) = &self.async_writer {
            return writer.send_fader(addr, level, pan);
        }
        let result = self.write_words_paced(&[(addr, level), (addr, pan)]);
        if let Err(e) = &result {
            log::warn!(
                "IF1 fader record 0x{addr:04x}=0x{level:04x}/0x{pan:04x} failed: {e:?}"
            );
        }
        result
    }

    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        if self.dry_run {
            return Ok(());
        }
        if self.model == Model::Ucx {
            if self.queue_words(words) {
                return Ok(());
            }
            return self.send_or_queue(words);
        }
        let result = self.send_or_queue(words);
        if let Err(e) = &result {
            log::warn!(
                "IF1 burst of {} words starting 0x{:04x} failed: {e:?}",
                words.len(),
                words.first().map(|w| w.0).unwrap_or(0)
            );
        }
        result
    }

    /// Hand a live write to the control-I/O worker, or send it inline
    /// when no worker is running (tests, and the synchronous fallback).
    fn send_or_queue(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        match &self.async_writer {
            Some(writer) => writer.send_words(words.to_vec()),
            None => self.write_words_paced(words),
        }
    }

    /// Wait until the background writer has sent everything queued.
    #[cfg(test)]
    fn flush_writer(&self) -> Result<(), Error> {
        match &self.async_writer {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }

    /// Append words to the open scene batch.  `false` means no batch is
    /// open, so the caller must send them now.
    fn queue_words(&self, words: &[(u16, u16)]) -> bool {
        if words.is_empty() {
            return false;
        }
        let mut slot = self.write_batch.lock().unwrap();
        match slot.as_mut() {
            Some(batch) => {
                batch.extend(words.iter().map(|&(a, v)| BatchOp::Word(a, v)));
                true
            }
            None => false,
        }
    }

    /// Append one fader record to the open scene batch.
    fn queue_fader(&self, addr: u16, level: u16, pan: u16) -> bool {
        let mut slot = self.write_batch.lock().unwrap();
        match slot.as_mut() {
            Some(batch) => {
                batch.push(BatchOp::Fader(addr, level, pan));
                true
            }
            None => false,
        }
    }

    /// Append a vendor write to the open batch, keeping its place in the
    /// word stream. `false` means no batch is open.
    fn queue_vendor(&self, request: u8, value: u16, index: u16) -> bool {
        let mut slot = self.write_batch.lock().unwrap();
        match slot.as_mut() {
            Some(batch) => {
                batch.push(BatchOp::Vendor {
                    request,
                    value,
                    index,
                });
                true
            }
            None => false,
        }
    }

    /// Send a word list in ABI-sized bursts, pacing each burst so the
    /// device FIFO can drain.  The hwdep layer splits at the same limit,
    /// but without the gap, so keep the chunking here.
    fn send_words_paced(
        transport: &Mutex<Box<dyn ControlTransport>>,
        words: &[(u16, u16)],
    ) -> Result<(), Error> {
        super::control_worker::paced_words(transport, words)
    }

    fn write_words_paced(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        Self::send_words_paced(&self.transport, words)
    }

    /// Start coalescing UCX IF1 words.  A no-op for the UC, whose writes
    /// are vendor requests rather than register bursts.
    fn begin_write_batch(&self) -> Option<WriteBatchGuard> {
        if self.dry_run || self.model != Model::Ucx {
            return None;
        }
        let mut slot = self.write_batch.lock().unwrap();
        let owns = slot.is_none();
        if owns {
            *slot = Some(Vec::with_capacity(HWDEP_MAX_WORDS));
        }
        drop(slot);
        Some(WriteBatchGuard {
            transport: Arc::clone(&self.transport),
            batch: Arc::clone(&self.write_batch),
            writer: self.async_writer.as_ref().map(Arc::clone),
            owns,
            active: true,
        })
    }

    /// Send everything queued so far but keep the batch open.
    fn flush_write_batch(&self) -> Result<(), Error> {
        if self.dry_run {
            return Ok(());
        }
        let ops = {
            let mut slot = self.write_batch.lock().unwrap();
            match slot.as_mut() {
                Some(batch) => std::mem::take(batch),
                None => Vec::new(),
            }
        };
        if ops.is_empty() {
            return Ok(());
        }
        match &self.async_writer {
            // The worker executes the batch in order before any later
            // queued operation, so ordering holds without a blocking wait.
            Some(writer) => writer.send_batch(ops),
            None => super::control_worker::exec_batch_inline(&self.transport, &ops),
        }
    }

    // ── UC write paths ────────────────────────────────────────────────

    fn matrix_source_index(channel: ChannelId) -> Option<usize> {
        match channel {
            ChannelId::Input(i) => Some(i),
            ChannelId::Playback(i) => Some(18 + i),
            ChannelId::Output(_) => None,
        }
    }

    fn matrix_source_channel(source: usize) -> Option<ChannelId> {
        match source {
            0..=17 => Some(ChannelId::Input(source)),
            18..=35 => Some(ChannelId::Playback(source - 18)),
            _ => None,
        }
    }

    /// Gain the per-pair channel model implies for one mono cell.
    /// Gain of one cell, whether or not the routing is active.  Internal
    /// writers that reproduce the device state (scene push, cue copy, output
    /// phase rewrite) use this; the UI-facing [`matrix_cell`] applies the
    /// routing test first.
    fn cell_gain(&self, channel: ChannelId, block: usize) -> Option<f32> {
        let source = Self::matrix_source_index(channel)?;
        if let Some(gain) = self.matrix_overrides.get(&(source, block)) {
            return Some(*gain);
        }
        if self.is_uc() {
            self.matrix_default(channel, block)
        } else {
            self.matrix_default_ucx(channel, block)
        }
    }

    fn matrix_default(&self, channel: ChannelId, block: usize) -> Option<f32> {
        if block >= BLOCKS {
            return None;
        }
        let pair = block / 2;
        match channel {
            ChannelId::Input(i) => {
                let ch = self.inputs.get(i)?;
                let volume = *ch.volumes.get(pair)?;
                if !self.input_pair_linked(i / 2) {
                    // An unlinked input is mono.  The UC has no output pan
                    // table, so its cell carries the equal-power pan.
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_split_equal_power(volume, pan);
                    Some(if block % 2 == 0 { left } else { right })
                } else if !self.output_linked(pair) {
                    // A split destination carries one source channel per
                    // mono block.
                    let base = i & !1;
                    let other = base ^ 1;
                    let left = self.inputs.get(base)?.volumes.get(pair).copied()?;
                    let right = self.inputs.get(other)?.volumes.get(pair).copied()?;
                    let balance =
                        self.inputs[base].pans.get(pair).copied().unwrap_or(0) as f32 / 100.0;
                    let gl = left * (1.0 - balance.max(0.0));
                    let gr = right * (1.0 + balance.min(0.0));
                    Some(if block % 2 == 0 { gl } else { gr })
                } else {
                    let base = i & !1;
                    let other = base ^ 1;
                    let left = self.inputs.get(base)?.volumes.get(pair).copied()?;
                    let right = self.inputs.get(other)?.volumes.get(pair).copied()?;
                    let balance =
                        self.inputs[base].pans.get(pair).copied().unwrap_or(0) as f32 / 100.0;
                    let gl = left * (1.0 - balance.max(0.0));
                    let gr = right * (1.0 + balance.min(0.0));
                    let [ll, lr, rl, rr] = width_ms_coefficients(
                        gl,
                        gr,
                        self.inputs[base].width,
                        self.inputs[base].ms_proc,
                    );
                    Some(if block % 2 == 0 {
                        if i % 2 == 0 {
                            ll
                        } else {
                            lr
                        }
                    } else if i % 2 == 0 {
                        rl
                    } else {
                        rr
                    })
                }
            }
            ChannelId::Playback(i) => {
                let base = i & !1;
                let other = base ^ 1;
                let linked = self.playback_linked(base / 2);
                if linked && !self.output_linked(pair) {
                    // A split destination carries one source channel per
                    // mono block.
                    let left = self.playbacks.get(base)?.volumes.get(pair).copied()?;
                    let right = self.playbacks.get(other)?.volumes.get(pair).copied()?;
                    let balance =
                        self.playbacks[base].pans.get(pair).copied().unwrap_or(0) as f32 / 100.0;
                    let gl = left * (1.0 - balance.max(0.0));
                    let gr = right * (1.0 + balance.min(0.0));
                    Some(if block % 2 == 0 { gl } else { gr })
                } else if linked {
                    let left = self.playbacks.get(base)?.volumes.get(pair).copied()?;
                    let right = self.playbacks.get(other)?.volumes.get(pair).copied()?;
                    let left = pan_split(
                        left,
                        self.playbacks[base].pans.get(pair).copied().unwrap_or(0),
                    )
                    .0;
                    let right = pan_split(
                        right,
                        self.playbacks[other].pans.get(pair).copied().unwrap_or(0),
                    )
                    .1;
                    let [ll, lr, rl, rr] = width_ms_coefficients(
                        left,
                        right,
                        self.playbacks[base].width,
                        self.playbacks[base].ms_proc,
                    );
                    Some(if block % 2 == 0 {
                        if i % 2 == 0 {
                            ll
                        } else {
                            lr
                        }
                    } else if i % 2 == 0 {
                        rl
                    } else {
                        rr
                    })
                } else {
                    // An unlinked playback channel is mono; the UC has no
                    // output pan table, so its cell carries the equal-power
                    // pan.
                    let ch = self.playbacks.get(i)?;
                    let volume = *ch.volumes.get(pair)?;
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_split_equal_power(volume, pan);
                    Some(if block % 2 == 0 { left } else { right })
                }
            }
            ChannelId::Output(_) => None,
        }
    }

    /// Gain the per-pair channel model implies for one UCX mono cell.
    /// UCX per-pair volume arrays are in internal (Phones-first) order;
    /// `block` is the display/DSP matrix block order.
    fn matrix_default_ucx(&self, channel: ChannelId, block: usize) -> Option<f32> {
        if block >= BLOCKS {
            return None;
        }
        let pair = self.output_order().get(block / 2).copied()?;
        let side = block % 2;
        match channel {
            ChannelId::Input(i) => {
                let ch = self.inputs.get(i)?;
                let volume = *ch.volumes.get(pair)?;
                if self.input_pair_linked(i / 2) {
                    if self.output_linked(pair) {
                        let base = i & !1;
                        let other = base ^ 1;
                        let left = self.inputs.get(base)?.volumes.get(pair).copied()?;
                        let right = self.inputs.get(other)?.volumes.get(pair).copied()?;
                        let balance =
                            self.inputs[base].pans.get(pair).copied().unwrap_or(0) as f32
                                / 100.0;
                        let gl = left * (1.0 - balance.max(0.0));
                        let gr = right * (1.0 + balance.min(0.0));
                        Some(if side == i % 2 {
                            if i % 2 == 0 { gl } else { gr }
                        } else {
                            0.0
                        })
                    } else {
                        // A split destination carries the pair level on both
                        // mono blocks.
                        Some(volume)
                    }
                } else {
                    // A mono input uses the equal-power pan into either
                    // destination shape.
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_split_equal_power(volume, pan);
                    Some(if side == 0 { left } else { right })
                }
            }
            ChannelId::Playback(i) => {
                let ch = self.playbacks.get(i)?;
                let volume = *ch.volumes.get(pair)?;
                if self.playback_linked(i / 2) {
                    if self.output_linked(pair) {
                        Some(if side == i % 2 { volume } else { 0.0 })
                    } else {
                        Some(volume)
                    }
                } else {
                    // A mono playback channel uses the equal-power pan into
                    // either destination shape.
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_split_equal_power(volume, pan);
                    Some(if side == 0 { left } else { right })
                }
            }
            ChannelId::Output(_) => None,
        }
    }

    /// A natural cell is the one the stereo-pair model already writes:
    /// a playback or stereo input channel into its own side of the output
    /// pair.  The four mono analog inputs are pan-derived instead, so a
    /// per-cell edit there is an override on that side only.
    fn matrix_natural(&self, channel: ChannelId, block: usize) -> bool {
        match channel {
            ChannelId::Input(i) => self.input_pair_linked(i / 2) && block % 2 == i % 2,
            ChannelId::Playback(i) => block % 2 == i % 2,
            ChannelId::Output(_) => false,
        }
    }

    /// Drop mono-input cell overrides when the pan/volume changes: the
    /// pair model is again the truth for both sides.
    fn clear_mono_input_cells(&mut self, idx: usize) {
        if idx < 4 {
            self.matrix_overrides
                .retain(|(source, _), _| *source != idx);
        }
    }

    /// Drop per-cell overrides for one source into one output pair.  A
    /// pair-level fader, pan or width edit replaces the custom cell
    /// routing for that source/pair.
    fn clear_pair_overrides(&mut self, channel: ChannelId, pair: usize) {
        let Some(source) = Self::matrix_source_index(channel) else {
            return;
        };
        let blocks = if self.is_uc() {
            [pair * 2, pair * 2 + 1]
        } else {
            let Some(dsp) = ucx::output_pair_dsp(pair) else {
                return;
            };
            [dsp, dsp + 1]
        };
        self.matrix_overrides
            .retain(|&(src, block), _| !(src == source && blocks.contains(&block)));
    }

    fn uc_output_phase(&self, block: usize) -> bool {
        let display_pair = block / 2;
        let side = block % 2;
        let internal_pair = self
            .output_order()
            .get(display_pair)
            .copied()
            .unwrap_or(display_pair);
        self.outputs
            .get(internal_pair * 2 + side)
            .is_some_and(|output| {
                if side == 0 {
                    output.phase_l
                } else {
                    output.phase_r
                }
            })
    }

    fn uc_write_matrix(&self, block: usize, source: usize, linear: f32) -> Result<(), Error> {
        let linear = match Self::matrix_source_channel(source) {
            Some(channel) if self.cell_mutes.contains(&(channel, block)) => 0.0,
            _ => linear,
        };
        let address = (block as u16) * uc::MIX_STRIDE + source as u16;
        let (mut value, index) = uc::matrix_word(linear, address);
        if linear > 0.0 && self.uc_output_phase(block) {
            value = !value;
        }
        if !self.matrix_word_changed(index as u32 | 0x8000_0000, value) {
            return Ok(());
        }
        self.vendor_out(protocol::req::MIXER, value, index)
    }

    /// Save every UC matrix cell of one output pair.  Used by the shared
    /// Control Room runtime for temporary monitor rewrites.
    fn uc_monitor_save_pair(&self, pair: usize) -> Vec<(usize, usize, f32)> {
        let mut saved = Vec::with_capacity(2 * 36);
        for block in [pair * 2, pair * 2 + 1] {
            for source in 0..36 {
                let Some(channel) = Self::matrix_source_channel(source) else {
                    continue;
                };
                let gain = self.cell_gain(channel, block).unwrap_or(0.0);
                saved.push((block, source, gain));
            }
        }
        saved
    }

    fn uc_monitor_restore(&self, saved: &[(usize, usize, f32)]) -> Result<(), Error> {
        for &(block, source, gain) in saved {
            self.uc_write_matrix(block, source, gain)?;
        }
        Ok(())
    }

    fn uc_monitor_clear_pair(&self, pair: usize) -> Result<(), Error> {
        for block in [pair * 2, pair * 2 + 1] {
            for source in 0..36 {
                self.uc_write_matrix(block, source, 0.0)?;
            }
        }
        Ok(())
    }

    fn uc_set_talkback_with(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        let result = self.uc_set_talkback_with_inner(on, config);
        self.settings.talkback_active = self.talkback_active;
        result
    }

    fn uc_set_talkback_with_inner(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        if on == self.talkback_active {
            if !on {
                return Ok(());
            }
            // Already engaged: restore the saved monitor levels and
            // re-engage below with the new config, instead of dropping
            // a dim/source change made while Talkback is on.
            if let Some(saved) = self.uc_monitor_saved.take() {
                self.uc_monitor_restore(&saved)?;
            }
            self.talkback_active = false;
        }
        if !on {
            if let Some(saved) = self.uc_monitor_saved.take() {
                self.uc_monitor_restore(&saved)?;
            }
            self.talkback_active = false;
            return Ok(());
        }
        self.talkback_config = *config;
        let Some(source) = config.source else {
            self.talkback_active = true;
            return Ok(());
        };
        if source >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("talkback input {source}")));
        }
        let receivers: Vec<usize> = self
            .outputs
            .chunks(2)
            .enumerate()
            .filter(|(_, pair)| pair.iter().any(|output| output.talkback))
            .map(|(pair, _)| pair)
            .collect();
        let main = self.settings.main_out;
        let mut pairs = receivers.clone();
        if let Some(main) = main {
            if !pairs.contains(&main) {
                pairs.push(main);
            }
        }
        if pairs.is_empty() {
            self.talkback_active = true;
            return Ok(());
        }
        let mut saved = Vec::new();
        for &pair in &pairs {
            saved.extend(self.uc_monitor_save_pair(pair));
        }
        for &pair in &pairs {
            let dim = if Some(pair) == main {
                config.listenback_dim_db
            } else {
                config.dim_db
            };
            let factor = 10f32.powf(dim.clamp(-65.0, 0.0) / 20.0);
            for source_index in 0..36 {
                let Some(channel) = Self::matrix_source_channel(source_index) else {
                    continue;
                };
                let old = self.cell_gain(channel, pair * 2).unwrap_or(0.0);
                let old_right = self.cell_gain(channel, pair * 2 + 1).unwrap_or(0.0);
                self.uc_write_matrix(pair * 2, source_index, old * factor)?;
                self.uc_write_matrix(pair * 2 + 1, source_index, old_right * factor)?;
            }
            self.uc_write_matrix(pair * 2, source, 0.7)?;
            if let Some(listen) = config
                .listenback
                .filter(|listen| *listen != source && Some(pair) == main)
            {
                self.uc_write_matrix(pair * 2 + 1, listen, 0.7)?;
            }
        }
        self.uc_monitor_saved = Some(saved);
        self.talkback_active = true;
        Ok(())
    }

    fn uc_set_cue(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if !on {
            if self
                .cue_state
                .as_ref()
                .is_some_and(|(source, _, _)| *source == idx)
            {
                self.uc_release_cue()?;
            }
            return Ok(());
        }
        if self.cue_state.is_some() {
            self.uc_release_cue()?;
        }
        let target = self
            .pfl_target
            .ok_or_else(|| Error::InvalidChannel("Cue needs a Cue/PFL target".into()))?;
        if target == idx {
            // Cueing the target pair itself forces CueChannel to -1, as
            // on UCX: the previous cue was released above, nothing engages.
            for output in &mut self.outputs {
                output.cue = false;
            }
            return Ok(());
        }
        let saved = self.uc_monitor_save_pair(target);
        for source in 0..36 {
            let left = self
                .cell_gain(
                    Self::matrix_source_channel(source)
                        .ok_or_else(|| Error::InvalidChannel("cue source".into()))?,
                    idx * 2,
                )
                .unwrap_or(0.0);
            let right = self
                .cell_gain(
                    Self::matrix_source_channel(source)
                        .ok_or_else(|| Error::InvalidChannel("cue source".into()))?,
                    idx * 2 + 1,
                )
                .unwrap_or(0.0);
            self.uc_write_matrix(target * 2, source, left)?;
            self.uc_write_matrix(target * 2 + 1, source, right)?;
        }
        self.uc_monitor_saved = Some(saved);
        self.cue_state = Some((idx, target, Vec::new()));
        // The UC copy is pair-wide: mark both channels of the cued pair,
        // as the UCX path does for a linked pair.  Without the flags the
        // strip button never lights and re-pressing re-engages instead
        // of releasing.
        for output in &mut self.outputs {
            output.cue = false;
        }
        if let Some(out) = self.outputs.get_mut(idx * 2) {
            out.cue = true;
        }
        if let Some(out) = self.outputs.get_mut(idx * 2 + 1) {
            out.cue = true;
        }
        Ok(())
    }

    fn uc_release_cue(&mut self) -> Result<(), Error> {
        if let Some(saved) = self.uc_monitor_saved.take() {
            self.uc_monitor_restore(&saved)?;
        }
        if let Some((_, _, _)) = self.cue_state.take() {
            for output in &mut self.outputs {
                output.cue = false;
            }
        }
        Ok(())
    }

    /// Level-neutral mono summing: attenuate each side by 6 dB before the
    /// sum.  A centred signal keeps its level instead of rising by 6 dB.
    const CONTROL_ROOM_MONO_SIDE_GAIN: f32 = 0.5;

    /// The monitor output affected by monitor actions.  Speaker B is the
    /// active path while it is switched on; otherwise Main Out is.
    fn control_room_active_monitor_pair(&self) -> Option<usize> {
        if self.settings.speaker_b {
            self.settings.main_b_out.or(self.settings.main_out)
        } else {
            self.settings.main_out
        }
    }

    /// Pairs changed by Dim and Recall.  Speaker B follows only while the
    /// link is enabled.
    fn control_room_dim_pairs(&self) -> Vec<usize> {
        let Some(main) = self.settings.main_out else {
            return Vec::new();
        };
        let mut pairs = vec![main];
        if self.speaker_b_linked {
            if let Some(b) = self.settings.main_b_out.filter(|b| *b != main) {
                pairs.push(b);
            }
        }
        pairs
    }

    /// Monitor-mute one assigned pair.  The UC has no monitor-mute word, so
    /// it uses the output mute; the UCX carries monitor-muted in `NN02` bit 1
    /// and preserves the output-mute bit.
    fn control_room_set_monitor_muted(&mut self, pair: usize, muted: bool) -> Result<(), Error> {
        let left = pair * 2;
        let right = left + 1;
        if right >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("monitor pair {pair}")));
        }
        if self.is_uc() {
            self.set_mute(ChannelId::Output(left), muted)?;
            self.set_mute(ChannelId::Output(right), muted)?;
        } else {
            for idx in [left, right] {
                let mute = self.outputs.get(idx).is_some_and(|output| output.mute);
                self.ucx_write_output_mode_value(idx, mute as u16 | if muted { 2 } else { 0 })?;
            }
        }
        Ok(())
    }

    /// The `0x3d00` word: the DSP output-pair index of the active monitor
    /// pair — the Speaker B pair while Speaker B is on, the Main pair
    /// while it is off. Speaker B on/off itself has no register; the word
    /// only names which pair is active.
    fn ucx_active_pair_word(&self) -> u16 {
        self.control_room_active_monitor_pair()
            .and_then(ucx::output_pair_dsp)
            .map(|dsp| (dsp / 2) as u16)
            .unwrap_or(0)
    }

    /// Write the device-specific active-pair word.  The UC keeps this
    /// state host-side.  `on` is the Speaker B state the calling sequence
    /// has already stored, so the word follows the stored monitor state.
    fn control_room_write_speaker_b_state(&mut self, _on: bool) -> Result<(), Error> {
        if !self.is_uc() {
            let value = self.ucx_active_pair_word();
            self.write_word(0x3d00, value)?;
        }
        Ok(())
    }

    /// Reconcile the Control Room monitor state with the assignment.
    ///
    /// The active monitor is a function of `(main_out, main_b_out,
    /// speaker_b)`, as in TotalMix's `GetActiveMainChannel`: Speaker B needs
    /// both a Main and a Speaker B assignment, and the inactive pair is
    /// monitor-muted. This enforces that invariant and applies the monitor
    /// mutes idempotently. It is called after any assignment or scene change
    /// so a flag restored against a not-yet-assigned pair cannot leave the
    /// monitor in an inconsistent state.
    /// Whether a monitor pair is monitor-muted under the live assignment.
    ///
    /// With a distinct Main and Speaker B assigned, the inactive monitor is
    /// silent: Main is monitor-muted while Speaker B is active, and Speaker B
    /// is monitor-muted while it is inactive. This is the single invariant
    /// behind both `reconcile_control_room` and every output-mode write, so no
    /// write transiently unmutes an inactive monitor (a monitor controller
    /// must never leak audio through a muted destination, even mid-scene).
    fn control_room_monitor_muted(&self, pair: usize) -> bool {
        let (Some(main), Some(b)) = (self.settings.main_out, self.settings.main_b_out) else {
            return false;
        };
        if main == b {
            return false;
        }
        if pair == main {
            self.settings.speaker_b
        } else if pair == b {
            !self.settings.speaker_b
        } else {
            false
        }
    }

    fn reconcile_control_room(&mut self) {
        if self.settings.main_out.is_none() || self.settings.main_b_out.is_none() {
            self.settings.speaker_b = false;
        }
        if let (Some(main), Some(b)) = (self.settings.main_out, self.settings.main_b_out) {
            if main != b {
                let main_muted = self.control_room_monitor_muted(main);
                let b_muted = self.control_room_monitor_muted(b);
                let _ = self.control_room_set_monitor_muted(main, main_muted);
                let _ = self.control_room_set_monitor_muted(b, b_muted);
            }
        }
    }

    fn uc_set_mono(&mut self, on: bool) -> Result<(), Error> {
        let Some(monitor) = self.control_room_active_monitor_pair() else {
            return Err(Error::InvalidChannel(
                "Mono needs an assigned monitor output".into(),
            ));
        };
        // The saved matrix is the real “Mono is applied” marker.  A stale
        // settings flag alone must not suppress the first rewrite: a scene
        // restore or a caller that pre-set the flag can leave it true while
        // the monitor matrix is still stereo.
        if self.settings.mono == on && self.uc_monitor_saved.is_some() == on {
            return Ok(());
        }
        if !on {
            if let Some(saved) = self.uc_monitor_saved.take() {
                self.uc_monitor_restore(&saved)?;
            }
            self.settings.mono = false;
            return Ok(());
        }
        let saved = self.uc_monitor_save_pair(monitor);
        for source in 0..36 {
            let left = self
                .cell_gain(
                    Self::matrix_source_channel(source)
                        .ok_or_else(|| Error::InvalidChannel("mono source".into()))?,
                    monitor * 2,
                )
                .unwrap_or(0.0);
            let right = self
                .cell_gain(
                    Self::matrix_source_channel(source)
                        .ok_or_else(|| Error::InvalidChannel("mono source".into()))?,
                    monitor * 2 + 1,
                )
                .unwrap_or(0.0);
            // Feed both monitor sides from both source sides.  Each side
            // is attenuated by 3 dB before the sum; the two contributions
            // then meet in the monitor pair.
            let mono = (left + right) * Self::CONTROL_ROOM_MONO_SIDE_GAIN;
            self.uc_write_matrix(monitor * 2, source, mono)?;
            self.uc_write_matrix(monitor * 2 + 1, source, mono)?;
        }
        self.uc_monitor_saved = Some(saved);
        self.settings.mono = true;
        Ok(())
    }

    fn uc_set_external_input(
        &mut self,
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    ) -> Result<(), Error> {
        self.settings.external_input_channel = source;
        self.settings.external_input_gain_db = gain_db;
        if let Some(saved) = self.uc_monitor_saved.take() {
            self.uc_monitor_restore(&saved)?;
        }
        self.settings.external_input = false;
        if !on {
            return Ok(());
        }
        let Some(main) = self.settings.main_out else {
            return Err(Error::InvalidChannel(
                "External Input needs an assigned Main Out".into(),
            ));
        };
        let source = source
            .ok_or_else(|| Error::InvalidChannel("External Input needs a source pair".into()))?;
        if source * 2 + 1 >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!(
                "External Input source pair {source}"
            )));
        }
        let gain = 10f32.powf(gain_db.clamp(-65.0, 0.0) / 20.0).clamp(0.0, 1.0);
        // External Input replaces the Main Out mix only.  Speaker B and
        // Phones keep their own submixes.
        let pair = main;
        let saved = self.uc_monitor_save_pair(pair);
        self.uc_monitor_clear_pair(pair)?;
        self.uc_write_matrix(pair * 2, source * 2, gain)?;
        self.uc_write_matrix(pair * 2 + 1, source * 2 + 1, gain)?;
        self.uc_monitor_saved = Some(saved);
        self.settings.external_input = true;
        Ok(())
    }

    fn set_external_input_inner(
        &mut self,
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    ) -> Result<(), Error> {
        self.settings.external_input_channel = source;
        self.settings.external_input_gain_db = gain_db;
        if self.is_uc() {
            return self.uc_set_external_input(on, source, gain_db);
        }
        let _batch = self.begin_write_batch();
        if self.settings.external_input {
            self.release_external_input()?;
        }
        if !on {
            return Ok(());
        }
        let pairs = self.control_room_monitor_pairs();
        if pairs.is_empty() {
            return Err(Error::InvalidChannel(
                "External Input needs an assigned Main Out".into(),
            ));
        }
        let source = source
            .ok_or_else(|| Error::InvalidChannel("External Input needs a source pair".into()))?;
        let left = source * 2;
        let right = left + 1;
        if right >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!(
                "External Input source pair {source}"
            )));
        }
        if self.settings.mute_fx {
            self.set_mute_fx(false)?;
        }
        // External Input replaces both monitor mixes, Main Out and Speaker B,
        // so the replacement stays in effect when the engineer switches
        // between them.  Phones and the other outputs keep their submixes.
        self.execute_external_steps(
            &totalcontrol_protocol::UCXUFX_EXTERNAL_ON.steps,
            source,
            gain_db,
            &pairs,
            &[],
        )
    }

    /// Rewrite every cell routed to one output after its phase changes.
    fn uc_rewrite_output_block(&self, internal_idx: usize) -> Result<(), Error> {
        let block = uc::matrix_block(internal_idx, self.output_order());
        for source in 0..self.inputs.len() + self.playbacks.len() {
            let Some(channel) = Self::matrix_source_channel(source) else {
                continue;
            };
            // The phase rewrite re-sends the device's existing cells, so take
            // the raw per-pair gain rather than the routed-cell view.
            let gain = self
                .matrix_overrides
                .get(&(source, block))
                .copied()
                .or_else(|| self.matrix_default(channel, block))
                .unwrap_or(0.0)
                * self.trim_gain(channel);
            self.uc_write_matrix(block, source, gain)?;
        }
        Ok(())
    }

    /// Write the complete 30-entry UC loopback bank.  The unit ignores a
    /// single-index update; TotalMix writes all 30 entries on every toggle.
    fn uc_write_loopback_bank(&self) -> Result<(), Error> {
        let mut values = [0u16; 30];
        for (internal, output) in self.outputs.iter().enumerate().take(18) {
            let block = uc::matrix_block(internal, self.output_order());
            if let Some(slot) = values.get_mut(block) {
                *slot = output.loopback as u16;
            }
        }
        for (index, value) in values.iter().enumerate() {
            self.vendor_out(protocol::req::LOOPBACK, *value, index as u16)?;
        }
        Ok(())
    }

    /// UC input phase is a separate `0x18` write.  The low code is
    /// `0x00` for input 1 and `0x24 + input` for inputs 2–4; the high
    /// bit selects normal (`0x4000`) or inverted (`0xc000`).
    fn uc_write_phase(&self, idx: usize, invert: bool) -> Result<(), Error> {
        let code = match idx {
            0 => 0x0000,
            1 => 0x0025,
            2 => 0x0026,
            3 => 0x0027,
            _ => {
                return Err(Error::InvalidChannel(format!(
                    "input {idx} has no phase on the UC"
                )))
            }
        };
        let index = if invert { 0xc000 | code } else { 0x4000 | code };
        let value = if invert { 0xfea9 } else { 0x0156 };
        self.vendor_out(protocol::req::PHASE, value, index)
    }

    fn uc_write_master(&self, block: usize, linear: f32) -> Result<(), Error> {
        let (value, index) = uc::matrix_word(linear, uc::MIX_MASTER + block as u16);
        self.vendor_out(protocol::req::MIXER, value, index)
    }

    /// Reproduce the app-level mixer push TotalMix sends to the UC.
    ///
    /// The order is taken from the connect capture
    /// `uc-connect-burst3-20261111.pcap`:
    ///
    /// 1. 30 × `0x15` with index 0..29 and value 0 (mute/dim bank reset);
    /// 2. for each output pair, all except Phones in descending internal
    ///    order, then Phones last:
    ///    - `0x1a` for the left and right channel (the value the front
    ///      panel displays, 1 dB code);
    ///    - `0x12` master for the left and right block (`992 + block`)
    ///      carrying the *same* level as the `0x1a` write;
    ///    - the 36 crosspoints for the left block and the right block,
    ///      interleaved source by source.
    ///
    /// The complete connect burst also writes the fixed `0x16`, `0x1b`,
    /// `0x10` and `0x17` prefix and the preamp gains.  The driver owns the
    /// fixed prefix; this function owns the 30 × `0x15`, 18 × `0x1a` and
    /// 666 × `0x12` mixer push.
    fn apply_uc_full_matrix(&mut self) -> Result<(), Error> {
        self.execute_full_mixer_steps(&totalcontrol_protocol::UC_FULL_MIXER.steps)
    }

    /// Execute the UC full-mixer sequence's steps.
    fn execute_full_mixer_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        for step in steps {
            match step {
                Step::WriteLoopbackBank => self.uc_write_loopback_bank()?,
                Step::WriteFullMatrixUc => {
        // The UC's outputs are numeric ascending (AN1/2 .. ADAT 7/8), so
        // the scene push walks the pairs in reverse hardware order with no
        // Phones exception.
        let pairs: Vec<usize> = (0..PAIRS).rev().collect();

        let sources = self.inputs.len() + self.playbacks.len();
        for pair in pairs {
            let left = pair * 2;
            let right = left + 1;
            let left_block = uc::matrix_block(left, self.output_order());
            let right_block = uc::matrix_block(right, self.output_order());

            // The front-panel code and the 14-bit master must carry the
            // same level.  TotalMix writes both for every output fader.
            for idx in [left, right] {
                let out = &self.outputs[idx];
                let gain = if out.mute { 0.0 } else { out.volume };
                if out.mute {
                    self.output_mute_saved.entry(idx).or_insert(out.volume);
                }
                self.uc_write_output_volume(idx, gain)?;
            }
            for (idx, block) in [(left, left_block), (right, right_block)] {
                let out = &self.outputs[idx];
                let gain = if out.mute { 0.0 } else { out.volume };
                self.uc_write_master(block, gain)?;
            }

            // TotalMix interleaves the two hardware blocks: L source 0,
            // R source 0, L source 1, R source 1, ...
            for source in 0..sources {
                let Some(channel) = Self::matrix_source_channel(source) else {
                    continue;
                };
                for block in [left_block, right_block] {
                    let gain =
                        self.cell_gain(channel, block).unwrap_or(0.0) * self.trim_gain(channel);
                    self.uc_write_matrix(block, source, gain)?;
                }
            }
        }
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in the full-mixer sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// The effective left/right gains of a linked UC input pair into one
    /// output pair, before the width/MS matrix.
    fn uc_input_pair_gains(&self, base: usize, pair: usize) -> (f32, f32) {
        let other = base ^ 1;
        let left = self.inputs[base].volumes.get(pair).copied().unwrap_or(0.0)
            * self.trim_gain(ChannelId::Input(base));
        let right = self.inputs[other].volumes.get(pair).copied().unwrap_or(0.0)
            * self.trim_gain(ChannelId::Input(other));
        let balance = self.inputs[base].pans.get(pair).copied().unwrap_or(0) as f32 / 100.0;
        (
            left * (1.0 - balance.max(0.0)),
            right * (1.0 + balance.min(0.0)),
        )
    }

    /// The effective left/right gains of a linked UC playback pair into one
    /// output pair, before the width/MS matrix.
    fn uc_playback_pair_gains(&self, base: usize, pair: usize) -> (f32, f32) {
        let other = base ^ 1;
        let left = self.playbacks[base]
            .volumes
            .get(pair)
            .copied()
            .unwrap_or(0.0)
            * self.trim_gain(ChannelId::Playback(base));
        let right = self.playbacks[other]
            .volumes
            .get(pair)
            .copied()
            .unwrap_or(0.0)
            * self.trim_gain(ChannelId::Playback(other));
        let left = pan_split(
            left,
            self.playbacks[base].pans.get(pair).copied().unwrap_or(0),
        )
        .0;
        let right = pan_split(
            right,
            self.playbacks[other].pans.get(pair).copied().unwrap_or(0),
        )
        .1;
        (left, right)
    }

    /// Rewrite one UC input pair's 2x2 matrix with width and MS Proc.
    fn uc_write_input_pair(&mut self, base: usize, pair: usize) -> Result<(), Error> {
        let other = base ^ 1;
        if other >= self.inputs.len() || pair >= PAIRS {
            return Err(Error::InvalidChannel(format!("input pair {base}/{pair}")));
        }
        let (gl, gr) = self.uc_input_pair_gains(base, pair);
        let [ll, lr, rl, rr] =
            width_ms_coefficients(gl, gr, self.inputs[base].width, self.inputs[base].ms_proc);
        self.record_routing(base, pair, ll.max(rl));
        self.record_routing(other, pair, lr.max(rr));
        self.uc_write_matrix(pair * 2, base, ll)?;
        self.uc_write_matrix(pair * 2, other, lr)?;
        self.uc_write_matrix(pair * 2 + 1, base, rl)?;
        self.uc_write_matrix(pair * 2 + 1, other, rr)
    }

    /// Rewrite one UC playback pair's 2x2 matrix with width and MS Proc.
    fn uc_write_playback_pair(&mut self, base: usize, pair: usize) -> Result<(), Error> {
        let other = base ^ 1;
        if other >= self.playbacks.len() || pair >= PAIRS {
            return Err(Error::InvalidChannel(format!(
                "playback pair {base}/{pair}"
            )));
        }
        let (gl, gr) = self.uc_playback_pair_gains(base, pair);
        let [ll, lr, rl, rr] = width_ms_coefficients(
            gl,
            gr,
            self.playbacks[base].width,
            self.playbacks[base].ms_proc,
        );
        let left = 18 + self.playbacks[base].id;
        let right = 18 + self.playbacks[other].id;
        self.record_routing(left, pair, ll.max(rl));
        self.record_routing(right, pair, lr.max(rr));
        // Playback phase negates the source's cells (host-side sign).
        let sl = self.playback_phase_sign(base);
        let sr = self.playback_phase_sign(other);
        let (ll, lr, rl, rr) = (ll * sl, lr * sr, rl * sl, rr * sr);
        self.uc_write_matrix(pair * 2, left, ll)?;
        self.uc_write_matrix(pair * 2, right, lr)?;
        self.uc_write_matrix(pair * 2 + 1, left, rl)?;
        self.uc_write_matrix(pair * 2 + 1, right, rr)
    }

    fn uc_write_input(&mut self, idx: usize, pair: usize, _volume: f32) -> Result<(), Error> {
        let pan = self.inputs[idx].pans.get(pair).copied().unwrap_or(0);
        // Any input can be mono or a linked stereo pair.  Only an unlinked
        // one is panned into both sides; a linked pair keeps left on the
        // left and right on the right, or the two channels sum to +6 dB on
        // a stereo bus.
        if !self.input_pair_linked(idx / 2) {
            let volume = self.inputs[idx].volumes.get(pair).copied().unwrap_or(0.0)
                * self.trim_gain(ChannelId::Input(idx));
            let (l, r) = pan_split_equal_power(volume, pan);
            // `pair` is the matrix display column (AN1/2 first), which is
            // already the raw UC matrix block order.  Do not run it through
            // matrix_block(): that maps the internal Phones-first order and
            // would shift every crosspoint.
            self.record_routing(idx, pair, l.max(r));
            self.uc_write_matrix(pair * 2, idx, l)?;
            return self.uc_write_matrix(pair * 2 + 1, idx, r);
        }
        // A stereo strip: one source per side, balance only.
        let base = idx & !1;
        let other = base ^ 1;
        if self.inputs[base].width != 1.0 || self.inputs[base].ms_proc {
            return self.uc_write_input_pair(base, pair);
        }
        let left = self.inputs[base].volumes.get(pair).copied().unwrap_or(0.0)
            * self.trim_gain(ChannelId::Input(base));
        let right = self.inputs[other].volumes.get(pair).copied().unwrap_or(0.0)
            * self.trim_gain(ChannelId::Input(other));
        let balance = pan.clamp(-100, 100) as f32 / 100.0;
        let gl = left * (1.0 - balance.max(0.0));
        let gr = right * (1.0 + balance.min(0.0));
        self.record_routing(base, pair, gl);
        self.record_routing(other, pair, gr);
        // The full 2x2 is written: a diagonal-only write leaves any
        // cross terms a previous width/MS state put on the unit.
        self.uc_write_matrix(pair * 2, base, gl)?;
        self.uc_write_matrix(pair * 2 + 1, other, gr)?;
        self.uc_write_matrix(pair * 2, other, 0.0)?;
        self.uc_write_matrix(pair * 2 + 1, base, 0.0)
    }

    fn uc_write_playback(&mut self, idx: usize, pair: usize, volume: f32) -> Result<(), Error> {
        let base = idx & !1;
        // A linked pair routes only through the pair writer (full 2x2):
        // at replay the odd member's cell record is hidden, so a
        // per-member write would never reach the partner's row.
        if self.playback_linked(base / 2) {
            return self.uc_write_playback_pair(base, pair);
        }
        let dev = self.playbacks[idx].id;
        let block = pair * 2 + (dev % 2);
        let pan = self.playbacks[idx].pans.get(pair).copied().unwrap_or(0);
        let volume = volume * self.trim_gain(ChannelId::Playback(idx));
        let (left, right) = pan_split(volume, pan);
        let gain = if dev % 2 == 0 { left } else { right };
        self.record_routing(18 + dev, pair, gain);
        let gain = gain * self.playback_phase_sign(idx);
        // `pair` is the display column; the raw UC block order is the same.
        self.uc_write_matrix(block, 18 + dev, gain)?;
        Ok(())
    }

    fn uc_write_output_volume(&self, idx: usize, volume: f32) -> Result<(), Error> {
        let Some(channel) = uc::encoder_channel(idx, self.output_order()) else {
            return Err(Error::InvalidChannel(format!("output {idx}")));
        };
        let raw = uc::output_attenuation(volume);
        self.vendor_out(protocol::req::PGA, raw as u16, channel as u16)
    }

    /// Keep the 14-bit `0x12` output master in step with the `0x1a`
    /// front-panel code.  TotalMix writes both on every output-fader move;
    /// the `0x12` master is what survives an engine restart, so writing
    /// only `0x1a` lets a later stream start jump back to the old master.
    fn uc_write_output_master(&self, idx: usize, volume: f32) -> Result<(), Error> {
        let block = uc::matrix_block(idx, self.output_order());
        self.uc_write_master(block, volume)
    }

    /// Write one output master.  A balance change writes one master
    /// per side (TMFX capture 2026-12-09: single `0x12` write per side
    /// at balance -0.5 and +0.5, bank bits 00 in both).  The name keeps
    /// the historical four-bank shape only; the write is single.
    fn uc_write_output_master_banks(&self, idx: usize, volume: f32) -> Result<(), Error> {
        let block = uc::matrix_block(idx, self.output_order());
        self.uc_write_master(block, volume)
    }

    fn uc_write_switch(&mut self, mask: u16, on: bool) -> Result<(), Error> {
        // The UC stores the switches and the reference levels in one
        // register.  A single-bit masked write is accepted by EP0 but the
        // switch bit does not change; write the complete register instead.
        let mask = mask as u32;
        let d = self.vendor_in(protocol::req::LEVELS, 0, 0, 4)?;
        if d.len() < 4 {
            return Err(Error::Io(std::io::Error::other(
                "short 0x17 read while changing a switch",
            )));
        }
        let current = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        let next = if on { current | mask } else { current & !mask };
        // TotalMix writes the complete switch/level register through
        // wIndex 0xf03f.  The narrower 0x0fc0 mask excludes the 48 V,
        // PAD and Inst bits and EP0 accepts it without moving them.
        self.vendor_out(protocol::req::LEVELS, next as u16, 0xf03f)?;

        // Keep the model tied to the register the unit actually accepted.
        let d = self.vendor_in(protocol::req::LEVELS, 0, 0, 4)?;
        let readback = u32::from_le_bytes([d[0], d[1], d[2], d.get(3).copied().unwrap_or(0)]);
        if (readback & mask != 0) != on {
            return Err(Error::Io(std::io::Error::other(format!(
                "0x17 switch mask 0x{mask:04x} did not read back as {on}"
            ))));
        }
        self.apply_uc_levels(readback);
        Ok(())
    }

    /// Apply the readable parts of the UC `0x17` register to the model.
    fn apply_uc_levels(&mut self, value: u32) {
        self.settings.line_out_ref = ((value >> 6) & 0x3) as u16;
        self.settings.line_in_ref = ((value >> 8) & 0x3) as u16;
        self.settings.phones_ref = ((value >> 10) & 0x3) as u16;
        for input in self.inputs.iter_mut().take(2) {
            input.phantom = false;
        }
        for (i, input) in self.inputs.iter_mut().enumerate() {
            if i < 2 {
                input.phantom = value & (1 << i) != 0;
            }
            if (2..4).contains(&i) {
                input.pad = value & (1 << (5 - i)) != 0;
                input.instrument = value & (1 << (7 - i)) != 0;
            }
        }
    }

    /// Read the UC switch register at open.  The matrix, gains and output
    /// volumes have no on-demand readback; this is the one parameter block
    /// that can be recovered before applying the host state.
    fn read_uc_levels(&mut self) {
        let _ = self.read_uc_levels_strict();
    }

    fn read_uc_levels_strict(&mut self) -> Result<(), Error> {
        let d = self.vendor_in(protocol::req::LEVELS, 0, 0, 4)?;
        if d.len() < 4 {
            return Err(Error::Io(std::io::Error::other(
                "short 0x17 read while reading the UC switches and references",
            )));
        }
        self.apply_uc_levels(u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        Ok(())
    }

    /// Re-read the UC device-settings group (`0x17` + `0x10`) and return
    /// it as a readable snapshot. A short or failed read is an error:
    /// callers must not compare or seed from partial settings.
    pub fn refresh_uc_device_settings(&mut self) -> Result<ReadableState, Error> {
        self.read_uc_levels_strict()?;
        self.read_uc_settings_strict()?;
        Ok(self.readable_state().unwrap_or_default())
    }

    /// Read the UC settings register at open.  Only the bits that map to
    /// `DeviceSettings` are applied; the host scene is written afterwards.
    fn read_uc_settings(&mut self) {
        let _ = self.read_uc_settings_strict();
    }

    fn read_uc_settings_strict(&mut self) -> Result<(), Error> {
        let d = self.vendor_in(protocol::req::SETTINGS, 0, 0, 4)?;
        if d.len() < 2 {
            return Err(Error::Io(std::io::Error::other(
                "short 0x10 read while reading the UC settings",
            )));
        }
        let v = u16::from_le_bytes([d[0], d[1]]);
        self.settings.clock_source = match (v >> 1) & 7 {
            0 => "Internal",
            1 => "SPDIF Coaxial",
            2 => "Optical",
            3 => "Word Clock",
            _ => "LTC",
        }
        .to_string();
        self.settings.spdif_professional = v & 0x0080 != 0;
        self.settings.optical_out_spdif = v & 0x0400 != 0;
        self.settings.word_clock_single_speed = v & 0x0040 != 0;
        self.settings.word_clock_termination = v & 0x0001 != 0;
        Ok(())
    }

    /// The UCX options word read form (`0x10` in) returns the options under
    /// mask `0x05cf`, little-endian; the bits above the mask are undocumented
    /// and are never written back. Measured on UCX firmware 46. Without this
    /// read the model keeps its defaults and a connect writes termination off
    /// over a unit that has it on.
    fn read_ucx_settings(&mut self) {
        if let Ok(d) = self.vendor_in(protocol::req::SETTINGS, 0, 0, 4) {
            if d.len() >= 2 {
                let v = u16::from_le_bytes([d[0], d[1]]) & 0x05cf;
                self.settings.clock_source = match (v >> 1) & 3 {
                    1 => "SPDIF Coaxial",
                    2 => "Optical",
                    3 => "Word Clock",
                    _ => "Internal",
                }
                .to_string();
                self.settings.word_clock_termination = v & 0x0008 != 0;
                self.settings.word_clock_single_speed = v & 0x0040 != 0;
                self.settings.spdif_professional = v & 0x0080 != 0;
                // Bit 8 is record dry: set means the capture is the raw input
                // without EQ and dynamics, so EQ + D for record is off.
                self.settings.eq_for_record = v & 0x0100 == 0;
                // Bit 10 set means optical SPDIF; clear means ADAT.
                self.settings.optical_out_spdif = v & 0x0400 != 0;
            }
        }
    }

    /// The UC options word (`0x10` / wIndex 1487): word clock input
    /// termination (bit 0), clock source (bits 1-3), word clock single
    /// speed (bit 6), SPDIF professional (bit 7), optical output SPDIF
    /// (bit 10).  All bits clear is the unit's default.
    fn uc_options_word(&self) -> u16 {
        let clock = match self.settings.clock_source.as_str() {
            "SPDIF Coaxial" | "SPDIF" => 1,
            "Optical" | "ADAT" => 2,
            "Word Clock" => 3,
            "LTC" => 4,
            _ => 0,
        };
        let mut v = (clock & 7) << 1;
        if self.settings.word_clock_termination {
            v |= 0x0001;
        }
        if self.settings.spdif_professional {
            v |= 0x0080;
        }
        if self.settings.optical_out_spdif {
            v |= 0x0400;
        }
        if self.settings.word_clock_single_speed {
            v |= 0x0040;
        }
        v
    }

    fn uc_write_options(&self) -> Result<(), Error> {
        self.vendor_out(protocol::req::SETTINGS, self.uc_options_word(), 1487)
    }

    // ── UCX write paths ───────────────────────────────────────────────

    /// Record one matrix word as sent; false when the cell already
    /// holds this word in the unit (TMFX dirty-flag flush: unchanged
    /// cells send nothing, the first send of a session always emits).
    fn matrix_word_changed(&self, key: u32, word: u16) -> bool {
        let mut sent = self.sent_matrix_words.lock().unwrap();
        match sent.insert(key, word) {
            None => true,
            Some(prev) => prev != word,
        }
    }

    fn ucx_write_matrix(&self, dsp_output: u8, source: Source, linear: f64) -> Result<(), Error> {
        let channel = match source {
            Source::Input(index) => ChannelId::Input(index),
            Source::Playback(index) => ChannelId::Playback(index),
        };
        let linear = if self.cell_mutes.contains(&(channel, dsp_output as usize)) {
            0.0
        } else {
            linear
        };
        let reg = ucx::matrix_reg(dsp_output, source);
        let value = ucx::matrix_gain(linear);
        if !self.matrix_word_changed(reg as u32, value) {
            return Ok(());
        }
        self.write_word(reg, value)?;
        // One coefficient, one cell. The address six output blocks later
        // (reg + 0x180) is another output's own matrix cell — e.g.
        // 0x4020 is AN 1/2 and 0x41A0 is Phones — so it must not be
        // written here; doing so replaced Phones' playback send with
        // AN 1/2's on every scene apply.
        Ok(())
    }

    /// Gains of an input pair into one routing, after trim and balance.
    fn ucx_input_pair_gains(&self, base: usize, pair: usize) -> (f32, f32) {
        let vol_base = self.inputs[base].volumes.get(pair).copied().unwrap_or(0.0);
        let vol_other = self.inputs[base ^ 1].volumes.get(pair).copied().unwrap_or(0.0);
        self.ucx_input_pair_gains_from(base, pair, vol_base, vol_other)
    }

    /// Pair gains from explicit member volumes: the stored pair pan
    /// balance and the per-side trims apply either way.
    fn ucx_input_pair_gains_from(
        &self,
        base: usize,
        pair: usize,
        vol_base: f32,
        vol_other: f32,
    ) -> (f32, f32) {
        let other = base ^ 1;
        let pan = self.inputs[base].pans.get(pair).copied().unwrap_or(0);
        let left = vol_base * self.dest_trim(ChannelId::Input(base), pair * 2);
        let right = vol_other * self.dest_trim(ChannelId::Input(other), pair * 2 + 1);
        let balance = pan.clamp(-100, 100) as f32 / 100.0;
        (
            left * (1.0 - balance.max(0.0)),
            right * (1.0 + balance.min(0.0)),
        )
    }

    /// The stored volume a fader-record word must carry for one input
    /// into one pair: the pre-staging volume while `write_input_send`
    /// stages effective volumes, else the model volume.
    fn record_volume(&self, idx: usize, pair: usize) -> f32 {
        if let Some((base, staged_pair, vol_base, vol_other)) = self.staged_record_volumes {
            if staged_pair == pair && idx == base {
                return vol_base;
            }
            if staged_pair == pair && idx == base ^ 1 {
                return vol_other;
            }
        }
        self.inputs[idx].volumes.get(pair).copied().unwrap_or(0.0)
    }

    /// Rewrite one routing's 2x2 matrix for an input pair, applying the
    /// pair's width.  Unchanged cells send nothing (sent-word cache);
    /// a silent routing still emits on its first write and on any
    /// transition.
    fn ucx_write_input_pair(&self, base: usize, pair: usize) -> Result<(), Error> {
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output pair {pair}")))?;
        let other = base ^ 1;
        let (gl, gr) = self.ucx_input_pair_gains(base, pair);
        let [ll, lr, rl, rr] =
            width_ms_coefficients(gl, gr, self.inputs[base].width, self.inputs[base].ms_proc);
        self.ucx_write_matrix(dsp as u8, Source::Input(base), ll as f64)?;
        self.ucx_write_matrix(dsp as u8, Source::Input(other), lr as f64)?;
        self.ucx_write_matrix(dsp as u8 + 1, Source::Input(base), rl as f64)?;
        self.ucx_write_matrix(dsp as u8 + 1, Source::Input(other), rr as f64)
    }

    fn ucx_write_input(&self, idx: usize, pair: usize, _volume: f32) -> Result<(), Error> {
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output pair {pair}")))?;
        let pan = self.inputs[idx].pans.get(pair).copied().unwrap_or(0);
        let base = idx & !1;
        if !self.input_pair_linked(idx / 2) {
            let volume = self.inputs[idx].volumes.get(pair).copied().unwrap_or(0.0);
            if self.inputs[base].width != 1.0 || self.inputs[base].ms_proc {
                self.ucx_write_input_pair(base, pair)?;
            } else {
                let (l, r) = pan_split_equal_power(volume, pan);
                let (l, r) = (
                    l * self.dest_trim(ChannelId::Input(idx), pair * 2),
                    r * self.dest_trim(ChannelId::Input(idx), pair * 2 + 1),
                );
                let source = Source::Input(idx);
                self.ucx_write_matrix(dsp as u8, source, l as f64)?;
                self.ucx_write_matrix(dsp as u8 + 1, source, r as f64)?;
            }
            let record_volume = self.record_volume(idx, pair);
            let level =
                ucx::linear_to_tenths(record_volume * self.dest_trim(ChannelId::Input(idx), pair * 2))
                    as i16;
            let pan_word = ucx::fader_pan(pan as i16);
            // The fader table is per output side.  Writing only the left
            // output leaves the right channel's table at its power-on
            // value, so AN2/AN4 have no post-fader signal until an output
            // volume change forces a refresh.
            for dsp_side in [dsp, dsp + 1] {
                let table = ucx::fader_table_reg(dsp_side as u8, idx);
                self.write_fader_record(table, ucx::fader_level(level), pan_word)?;
            }
            return Ok(());
        }
        // Stereo strip: source `base` on the left, `base^1` on the right.
        let other = base ^ 1;
        let (gl, gr) = self.ucx_input_pair_gains(base, pair);
        if self.inputs[base].width != 1.0 || self.inputs[base].ms_proc {
            self.ucx_write_input_pair(base, pair)?;
        } else {
            // The full 2x2 is written: a diagonal-only write leaves any
            // cross terms a previous width/MS state put on the unit.
            self.ucx_write_matrix(dsp as u8, Source::Input(base), gl as f64)?;
            self.ucx_write_matrix(dsp as u8 + 1, Source::Input(other), gr as f64)?;
            self.ucx_write_matrix(dsp as u8, Source::Input(other), 0.0)?;
            self.ucx_write_matrix(dsp as u8 + 1, Source::Input(base), 0.0)?;
        }
        // The fader records carry the stored levels (the unit mirrors
        // them into the stand-alone record); only the matrix above
        // carries the staged effective levels. Record shape follows the
        // decoded law: each member record carries its own stored level
        // and the pair balance as its pan word. The matrix above keeps
        // the balance-factored gains that carry the audio.
        let rl = self.record_volume(base, pair)
            * self.dest_trim(ChannelId::Input(base), pair * 2);
        let rr = self.record_volume(other, pair)
            * self.dest_trim(ChannelId::Input(other), pair * 2 + 1);
        let pan_word = ucx::fader_pan(pan as i16);
        for dsp_side in [dsp, dsp + 1] {
            let t0 = ucx::fader_table_reg(dsp_side as u8, base);
            let t1 = ucx::fader_table_reg(dsp_side as u8, other);
            self.write_fader_record(
                t0,
                ucx::fader_level(ucx::linear_to_tenths(rl) as i16),
                pan_word,
            )?;
            self.write_fader_record(
                t1,
                ucx::fader_level(ucx::linear_to_tenths(rr) as i16),
                pan_word,
            )?;
        }
        Ok(())
    }

    /// Rewrite one routing's 2x2 matrix for a playback pair.
    fn ucx_write_playback_pair(&self, base: usize, pair: usize) -> Result<(), Error> {
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output pair {pair}")))?;
        let other = base ^ 1;
        let gl = self.playbacks[base]
            .volumes
            .get(pair)
            .copied()
            .unwrap_or(0.0)
            * self.dest_trim(ChannelId::Playback(base), pair * 2);
        let gr = self.playbacks[other]
            .volumes
            .get(pair)
            .copied()
            .unwrap_or(0.0)
            * self.dest_trim(ChannelId::Playback(other), pair * 2 + 1);
        // Balance applies at write time from the stored pans, like the
        // input pair gains: the louder side stays, the other attenuates.
        let balance = self.playbacks[base]
            .pans
            .get(pair)
            .copied()
            .unwrap_or(0)
            .clamp(-100, 100) as f32
            / 100.0;
        let gl = gl * (1.0 - balance.max(0.0));
        let gr = gr * (1.0 + balance.min(0.0));
        let dev_l = self.playbacks[base].id;
        let dev_r = self.playbacks[other].id;
        let [ll, lr, rl, rr] = width_ms_coefficients(
            gl,
            gr,
            self.playbacks[base].width,
            self.playbacks[base].ms_proc,
        );
        // Playback phase negates the source's cells (host-side sign).
        let sl = self.playback_phase_sign(base);
        let sr = self.playback_phase_sign(other);
        let (ll, lr, rl, rr) = (ll * sl, lr * sr, rl * sl, rr * sr);
        self.ucx_write_matrix(dsp as u8, Source::Playback(dev_l), ll as f64)?;
        self.ucx_write_matrix(dsp as u8, Source::Playback(dev_r), lr as f64)?;
        self.ucx_write_matrix(dsp as u8 + 1, Source::Playback(dev_l), rl as f64)?;
        self.ucx_write_matrix(dsp as u8 + 1, Source::Playback(dev_r), rr as f64)
    }

    fn ucx_write_playback(&self, idx: usize, pair: usize, volume: f32) -> Result<(), Error> {
        let dev = self.playbacks[idx].id;
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output pair {pair}")))?;
        // A linked pair routes only through the pair writer: it writes
        // the full 2x2 (both members, both rows, width/MS coefficients,
        // balance at write time). A per-member write would leave the
        // partner's row at whatever the unit already held — at replay
        // the odd member's cell record is hidden, so its row is never
        // written by any other call.
        if self.playback_linked(idx / 2) {
            return self.ucx_write_playback_pair(idx & !1, pair);
        }
        // Mono: pan splits this channel's own level across both sides,
        // like the UC path and the UCX mono input.
        let pan = self.playbacks[idx].pans.get(pair).copied().unwrap_or(0);
        let (l, r) = pan_split_equal_power(volume, pan);
        let l = l * self.dest_trim(ChannelId::Playback(idx), pair * 2);
        let r = r * self.dest_trim(ChannelId::Playback(idx), pair * 2 + 1);
        let sign = self.playback_phase_sign(idx);
        let (l, r) = (l * sign, r * sign);
        let source = Source::Playback(dev);
        self.ucx_write_matrix(dsp as u8, source, l as f64)?;
        self.ucx_write_matrix((dsp + 1) as u8, source, r as f64)
    }

    fn ucx_write_output_volume(&self, idx: usize, volume: f32) -> Result<(), Error> {
        let pair = idx / 2;
        let side = idx % 2;
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        let channel = ucx::output_channel(dsp + side);
        let value = ucx::linear_to_tenths(volume);
        self.write_word(ucx::channel_reg(channel, ucx::offset::MUTE_OR_FADER), value)
    }

    fn ucx_input_word_matches_pre_connect(&self, idx: usize, offset: u8, value: u16) -> bool {
        let reg = ucx::channel_reg(ucx::input_channel(idx), offset);
        self.pre_connect_words.get(&reg).copied() == Some(value)
    }

    fn ucx_output_reg(idx: usize, offset: u8) -> Option<u16> {
        let dsp = ucx::output_pair_dsp(idx / 2)?;
        Some(ucx::channel_reg(ucx::output_channel(dsp + idx % 2), offset))
    }

    fn ucx_output_word_matches_pre_connect(&self, idx: usize, offset: u8, value: u16) -> bool {
        let Some(reg) = Self::ucx_output_reg(idx, offset) else {
            return false;
        };
        self.pre_connect_words.get(&reg).copied() == Some(value)
    }

    /// Whether the pre-connect dump already holds this output's scene
    /// level.  Compare the raw tenths value, not the converted f32, so the
    /// decision matches the word that would be written.
    fn ucx_output_volume_matches_pre_connect(&self, idx: usize, volume: f32) -> bool {
        self.ucx_output_word_matches_pre_connect(
            idx,
            ucx::offset::MUTE_OR_FADER,
            ucx::linear_to_tenths(volume.clamp(0.0, 2.0)),
        )
    }

    /// Whether both sides of this output pair already have the requested
    /// stereo/mono mode.
    fn ucx_output_stereo_matches_pre_connect(&self, idx: usize, linked: bool) -> bool {
        let pair = idx / 2;
        [pair * 2, pair * 2 + 1].into_iter().all(|i| {
            self.ucx_output_word_matches_pre_connect(i, ucx::offset::OUTPUT_STEREO, linked as u16)
        })
    }

    /// Whether both sides already hold this balance value.
    fn ucx_output_balance_matches_pre_connect(&self, idx: usize, balance: i8) -> bool {
        let pair = idx / 2;
        [pair * 2, pair * 2 + 1].into_iter().all(|i| {
            self.ucx_output_word_matches_pre_connect(
                i,
                ucx::offset::FX_SEND_OR_BALANCE,
                balance as i16 as u16,
            )
        })
    }

    /// The output mode word: bit 0 = mute, bit 1 = monitor-muted.
    ///
    /// Bit 1 follows the Control Room monitor invariant
    /// (`control_room_monitor_muted`): the inactive monitor of a distinct
    /// Main/Speaker B pair is muted. Every output-mode write carries the
    /// correct bit, so a scene apply never transiently unmutes the inactive
    /// monitor before a later reconcile pass.
    fn ucx_write_output_mode(&self, idx: usize, mute: bool) -> Result<(), Error> {
        let pair = idx / 2;
        let monitor_muted = self.control_room_monitor_muted(pair);
        self.ucx_write_output_mode_value(idx, (mute as u16) | ((monitor_muted as u16) << 1))
    }

    fn ucx_write_output_mode_value(&self, idx: usize, value: u16) -> Result<(), Error> {
        let pair = idx / 2;
        let side = idx % 2;
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        let channel = ucx::output_channel(dsp + side);
        self.write_word(ucx::channel_reg(channel, ucx::offset::OUTPUT_MUTE), value)
    }

    fn ucx_write_output_mute(&self, idx: usize, mute: bool) -> Result<(), Error> {
        self.ucx_write_output_mode(idx, mute)
    }

    /// Write the gain in 0.1 dB units (`NN07`).
    fn ucx_write_input_gain(&self, idx: usize, tenths_db: u32) -> Result<(), Error> {
        let channel = ucx::input_channel(idx);
        self.write_word(
            ucx::channel_reg(channel, ucx::offset::GAIN_REFLEVEL_OR_PHASE),
            tenths_db.min(0xffff) as u16,
        )
    }

    fn ucx_write_input_gain_right(&self, idx: usize, tenths_db: u32) -> Result<(), Error> {
        let channel = ucx::input_channel(idx);
        self.write_word(
            ucx::channel_reg(channel, ucx::offset::GAIN_REFLEVEL_OR_PHASE) + 0x100,
            tenths_db.min(0xffff) as u16,
        )
    }

    fn ucx_write_input_hiz(&self, idx: usize, on: bool) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::HI_Z),
            on as u16,
        )
    }

    fn ucx_write_input_phase(&self, idx: usize, on: bool) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_PHASE),
            on as u16,
        )
    }

    /// 48 V (inputs 1/2) and Level (inputs 3/4) share `NN08`.
    fn ucx_write_input_48v(&self, idx: usize, on: bool) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_LEVEL_OR_48V),
            on as u16,
        )
    }

    fn ucx_write_input_level(&self, idx: usize, level: InputLevel) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_LEVEL_OR_48V),
            level.code(),
        )
    }

    fn ucx_write_autoset(&self, idx: usize, on: bool) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::AUTOSET),
            on as u16,
        )
    }

    /// Execute one UC protocol binding against this backend.
    /// Arms mirror the UC setters: switch/reference writes are masked
    /// read-modify-writes of the `0x17` word, preamp gains rewrite all
    /// four words (driver flush law), phase uses the `0x18` form.
    fn apply_uc_binding(
        &mut self,
        binding: &totalcontrol_protocol::FieldBinding,
        channel: ChannelId,
        scalar: totalcontrol_protocol::Scalar,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::{Codec, FieldId, Scalar, WireWrite};
        let ChannelId::Input(input) = channel else {
            return Err(Error::InvalidChannel(format!(
                "UC binding requires an input channel, got {channel:?}"
            )));
        };
        match (binding.field, binding.wire, binding.codec, scalar) {
            (FieldId::Phase, WireWrite::UcVendor { request: 0x18 }, Codec::PhaseWord, Scalar::Bool(on)) => {
                self.uc_write_phase(input, on)?;
                self.inputs[input].phase = on;
                Ok(())
            }
            (FieldId::Phantom, WireWrite::UcMaskedRegister { request: 0x17, .. }, Codec::MaskedBoolWord, Scalar::Bool(on)) => {
                if input >= 2 {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no phantom switch on the UC"
                    )));
                }
                let mut targets = vec![input];
                if self.input_pair_linked(input / 2) {
                    targets.push(input ^ 1);
                }
                for target in targets {
                    self.uc_write_switch(1u16 << target, on)?;
                    self.inputs[target].phantom = on;
                }
                Ok(())
            }
            (FieldId::Pad, WireWrite::UcMaskedRegister { request: 0x17, .. }, Codec::MaskedBoolWord, Scalar::Bool(on)) => {
                if !(2..4).contains(&input) {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no pad"
                    )));
                }
                let mut targets = vec![input];
                if self.input_pair_linked(input / 2) {
                    targets.push(input ^ 1);
                }
                for target in targets {
                    self.uc_write_switch(1 << (5 - target), on)?;
                    self.inputs[target].pad = on;
                }
                Ok(())
            }
            (FieldId::Instrument, WireWrite::UcMaskedRegister { request: 0x17, .. }, Codec::MaskedBoolWord, Scalar::Bool(on)) => {
                if !(2..4).contains(&input) {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no instrument switch"
                    )));
                }
                let mut targets = vec![input];
                if self.input_pair_linked(input / 2) {
                    targets.push(input ^ 1);
                }
                for target in targets {
                    self.uc_write_switch(1 << (7 - target), on)?;
                    self.inputs[target].instrument = on;
                }
                Ok(())
            }
            (FieldId::ReferenceLevel, WireWrite::UcMaskedRegister { request: 0x17, .. }, Codec::RefCodeWord { shift }, Scalar::Index(raw)) => {
                self.write_uc_reference(shift as u16, raw.min(u16::MAX as u32) as u16)
            }
            (FieldId::PreampGain, WireWrite::UcVendor { request: 0x1a }, Codec::IndexWord, Scalar::Index(gain)) => {
                if input >= 4 {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no preamp"
                    )));
                }
                let clamped = gain.min(if input < 2 { 65 } else { 36 });
                self.inputs[input].gain = Some(clamped);
                for i in 0..4 {
                    let max = if i < 2 { 65 } else { 36 };
                    let g = self.inputs[i].gain.unwrap_or(0).min(max);
                    self.vendor_out(protocol::req::PGA, g as u16, i as u16)?;
                }
                Ok(())
            }
            _ => Err(Error::InvalidChannel(format!(
                "unsupported UC binding {:?} {:?} {:?} {:?}",
                binding.field, binding.wire, binding.codec, scalar
            ))),
        }
    }

    /// Execute one protocol binding against this backend: the generic
    /// writing machine for atomic UCX-class input bool words.
    ///
    /// Only `UcxChannelWord` + `BoolWord` bindings execute here; every
    /// other wire form or codec is rejected. The per-field guards and
    /// the write/model order mirror the corresponding setters exactly
    /// (`set_phase`, `set_autoset`, `set_input_record`): Phase and
    /// AutoSet write first, Record updates the model first.
    pub fn apply_binding(
        &mut self,
        binding: &totalcontrol_protocol::FieldBinding,
        channel: ChannelId,
        _dest: Option<u8>,
        scalar: totalcontrol_protocol::Scalar,
    ) -> Result<(), Error> {
        if self.is_uc() {
            return self.apply_uc_binding(binding, channel, scalar);
        }
        let ChannelId::Input(input) = channel else {
            return Err(Error::InvalidChannel(format!(
                "UCX binding requires an input channel, got {channel:?}"
            )));
        };
        use totalcontrol_protocol::{Codec, FieldId, Scalar, WireWrite};
        let totalcontrol_protocol::WireWrite::UcxChannelWord { offset } = binding.wire else {
            return Err(Error::InvalidChannel(format!(
                "binding wire form is not a UCX channel word: {:?}",
                binding.wire
            )));
        };
        let on = match (binding.codec, scalar) {
            (Codec::BoolWord, Scalar::Bool(on)) => Some(on),
            (Codec::LevelCodeWord, Scalar::Index(_))
            | (Codec::IndexWord, Scalar::Index(_))
            | (Codec::DbTenthsWord, Scalar::Number(_))
            | (Codec::EqFieldWord, _)
            | (Codec::DynamicsFieldWord, _) => None,
            _ => {
                return Err(Error::InvalidChannel(format!(
                    "codec {:?} does not accept scalar {:?}",
                    binding.codec, scalar
                )))
            }
        };
        if input >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {input}")));
        }
        // Field guards and model order mirror the setters.
        match binding.field {
            FieldId::Phase => {
                let on = on.expect("bool scalar checked above");
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(input), offset),
                    on as u16,
                )?;
                self.inputs[input].phase = on;
            }
            FieldId::AutoSet => {
                let on = on.expect("bool scalar checked above");
                if input >= 2 {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no AutoSet on the UCX"
                    )));
                }
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(input), offset),
                    on as u16,
                )?;
                self.inputs[input].autoset = on;
            }
            FieldId::Record => {
                let on = on.expect("bool scalar checked above");
                self.inputs[input].record = on;
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(input), offset),
                    on as u16,
                )?;
            }
            FieldId::Phantom => {
                let on = on.expect("bool scalar checked above");
                if input >= 2 {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no phantom switch on the UCX"
                    )));
                }
                // Mirror the trait pair wrapper: a linked pair writes
                // both members, addressed channel first.
                let mut targets = vec![input];
                if self.input_pair_linked(input / 2) {
                    targets.push(input ^ 1);
                }
                for target in targets {
                    self.write_word(
                        ucx::channel_reg(ucx::input_channel(target), offset),
                        on as u16,
                    )?;
                    self.inputs[target].phantom = on;
                }
            }
            FieldId::Instrument => {
                let on = on.expect("bool scalar checked above");
                if !(2..4).contains(&input) {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no instrument switch"
                    )));
                }
                // Mirror the trait pair wrapper: linked pair writes both.
                let mut targets = vec![input];
                if self.input_pair_linked(input / 2) {
                    targets.push(input ^ 1);
                }
                for target in targets {
                    self.write_word(
                        ucx::channel_reg(ucx::input_channel(target), offset),
                        on as u16,
                    )?;
                    self.inputs[target].instrument = on;
                }
            }
            FieldId::ReferenceLevel => {
                let Scalar::Index(raw) = scalar else {
                    return Err(Error::InvalidChannel(
                        "LevelCodeWord binding requires an index scalar".into(),
                    ));
                };
                let raw = raw.min(u16::MAX as u32) as u16;
                if (2..4).contains(&input) {
                    let level =
                        InputLevel::from_code(raw).unwrap_or(InputLevel::Plus4dBu);
                    self.write_word(
                        ucx::channel_reg(ucx::input_channel(input), offset),
                        level.code(),
                    )?;
                }
                self.inputs[input].ref_level = raw;
                self.inputs[input].level = InputLevel::from_code(raw);
            }
            FieldId::PreampGain => {
                let Scalar::Index(gain) = scalar else {
                    return Err(Error::InvalidChannel(
                        "IndexWord binding requires an index scalar".into(),
                    ));
                };
                if input >= 4 {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no preamp"
                    )));
                }
                let max = if input < 2 { 65 } else { 24 };
                let gain = gain.min(max);
                let tenths = if input < 2 { gain * 10 } else { gain * 5 };
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(input), offset),
                    tenths.min(0xffff) as u16,
                )?;
                self.inputs[input].gain = Some(gain);
            }
            FieldId::FxSend => {
                let Scalar::Number(db) = scalar else {
                    return Err(Error::InvalidChannel(
                        "DbTenthsWord binding requires a number scalar".into(),
                    ));
                };
                let stored = if db <= -300.0 {
                    -300.0
                } else {
                    db.clamp(-65.0, 0.0)
                };
                let word_db = stored.clamp(-65.0, 0.0);
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(input), offset),
                    (word_db * 10.0).round() as i16 as u16,
                )?;
                self.inputs[input].fx_send_db = stored;
            }
            FieldId::EqEnabled | FieldId::LowCutEnabled => {
                let Scalar::Bool(on) = scalar else {
                    return Err(Error::InvalidChannel(
                        "EQ enable binding requires a bool scalar".into(),
                    ));
                };
                if let Some(eq) = self.inputs[input].eq.as_mut() {
                    if binding.field == FieldId::EqEnabled {
                        eq.enabled = on;
                    } else {
                        eq.low_cut_enabled = on;
                    }
                }
                self.sync_input_eq(input);
                let settings = self.input_settings[input];
                self.ucx_write_channel_settings(input, false, &settings)?;
            }
            FieldId::LowCutFreq
            | FieldId::EqBand1Freq
            | FieldId::EqBand2Freq
            | FieldId::EqBand3Freq
            | FieldId::EqBand1Q
            | FieldId::EqBand2Q
            | FieldId::EqBand3Q
            | FieldId::EqBand1Gain
            | FieldId::EqBand2Gain
            | FieldId::EqBand3Gain => {
                let Scalar::Number(value) = scalar else {
                    return Err(Error::InvalidChannel(
                        "EQ field binding requires a number scalar".into(),
                    ));
                };
                let q_limits =
                    crate::presets::eq_q_range(self.reverb_product_and_version());
                let eq = self.inputs[input].eq.as_mut();
                match binding.field {
                    FieldId::LowCutFreq => {
                        if let Some(eq) = eq {
                            eq.low_cut_freq_hz =
                                value.round().clamp(20.0, 500.0) as u16;
                        }
                    }
                    FieldId::EqBand1Freq | FieldId::EqBand2Freq | FieldId::EqBand3Freq => {
                        let band = match binding.field {
                            FieldId::EqBand1Freq => 0,
                            FieldId::EqBand2Freq => 1,
                            _ => 2,
                        };
                        if let Some(eq) = eq {
                            eq.bands[band].freq_hz =
                                value.round().clamp(20.0, 20_000.0) as u16;
                        }
                    }
                    FieldId::EqBand1Q | FieldId::EqBand2Q | FieldId::EqBand3Q => {
                        let band = match binding.field {
                            FieldId::EqBand1Q => 0,
                            FieldId::EqBand2Q => 1,
                            _ => 2,
                        };
                        if let Some(eq) = eq {
                            eq.bands[band].q = value.clamp(q_limits.0, q_limits.1);
                        }
                    }
                    _ => {
                        let band = match binding.field {
                            FieldId::EqBand1Gain => 0,
                            FieldId::EqBand2Gain => 1,
                            _ => 2,
                        };
                        if let Some(eq) = eq {
                            eq.bands[band].gain_db = value.clamp(-20.0, 20.0);
                        }
                    }
                }
                self.sync_input_eq(input);
                let settings = self.input_settings[input];
                self.ucx_write_channel_settings(input, false, &settings)?;
            }
            FieldId::LowCutSlope => {
                let Scalar::Index(slope) = scalar else {
                    return Err(Error::InvalidChannel(
                        "EQ slope binding requires an index scalar".into(),
                    ));
                };
                if let Some(eq) = self.inputs[input].eq.as_mut() {
                    eq.low_cut_slope_db_oct = (slope.min(255) as u8).clamp(6, 24);
                }
                self.sync_input_eq(input);
                let settings = self.input_settings[input];
                self.ucx_write_channel_settings(input, false, &settings)?;
            }
            FieldId::EqBand1Type | FieldId::EqBand3Type => {
                let Scalar::Index(code) = scalar else {
                    return Err(Error::InvalidChannel(
                        "EQ type binding requires an index scalar".into(),
                    ));
                };
                let band = if binding.field == FieldId::EqBand1Type { 0 } else { 2 };
                let band_type = match (band, code.min(3)) {
                    (0, 1) => EqBandType::LowShelf,
                    (2, 1) => EqBandType::HighShelf,
                    (2, 2) => EqBandType::LowPass,
                    _ => EqBandType::Bell,
                };
                let Some(eq) = self.inputs[input].eq.as_mut() else {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no EQ"
                    )));
                };
                eq.bands[band].band_type = band_type;
                self.sync_input_eq(input);
                let settings = self.input_settings[input];
                self.ucx_write_channel_settings(input, false, &settings)?;
            }
            FieldId::AutoLevelEnabled
            | FieldId::DynamicsEnabled
            | FieldId::AutoMaxGain
            | FieldId::AutoHeadroom
            | FieldId::AutoRise
            | FieldId::CompGain
            | FieldId::CompAttack
            | FieldId::CompRelease
            | FieldId::CompThreshold
            | FieldId::CompRatio
            | FieldId::ExpThreshold
            | FieldId::ExpRatio => {
                let Scalar::Number(value) = scalar else {
                    return Err(Error::InvalidChannel(
                        "dynamics binding requires a number scalar".into(),
                    ));
                };
                let on = value >= 0.5;
                let Some(dynamics) = self.inputs[input].dynamics.as_mut() else {
                    return Err(Error::InvalidChannel(format!(
                        "input {input} has no dynamics"
                    )));
                };
                match binding.field {
                    FieldId::AutoLevelEnabled => dynamics.auto_level = on,
                    FieldId::DynamicsEnabled => dynamics.on = on,
                    FieldId::AutoMaxGain => dynamics.auto_max_gain_db = value.clamp(0.0, 18.0),
                    FieldId::AutoHeadroom => dynamics.auto_headroom_db = value.clamp(3.0, 12.0),
                    FieldId::AutoRise => dynamics.auto_rise_s = value.clamp(0.1, 9.9),
                    FieldId::CompGain => dynamics.gain_db = value.clamp(-30.0, 30.0),
                    FieldId::CompAttack => {
                        dynamics.attack_ms = value.round().clamp(0.0, 200.0) as u16
                    }
                    FieldId::CompRelease => {
                        dynamics.release_ms = value.round().clamp(100.0, 999.0) as u16
                    }
                    FieldId::CompThreshold => {
                        dynamics.comp_threshold_db = value.clamp(-60.0, 0.0)
                    }
                    FieldId::CompRatio => dynamics.comp_ratio = value.clamp(1.0, 10.0),
                    FieldId::ExpThreshold => {
                        dynamics.exp_threshold_db = value.clamp(-99.0, -20.0)
                    }
                    _ => dynamics.exp_ratio = value.clamp(1.0, 10.0),
                }
                let mutated = *dynamics;
                self.ucx_write_dynamics(ChannelId::Input(input), &mutated)?;
                self.inputs[input].dynamics = Some(mutated.clamped());
            }
            other => {
                return Err(Error::InvalidChannel(format!(
                    "no machine model update for field {other:?}"
                )))
            }
        }
        Ok(())
    }

    /// Fold a channel's dynamics / Auto Level values into the cached
    /// `ChannelSettings` without writing them.  `ucx_write_channel_settings`
    /// writes the same 12 registers, so a scene apply can update the cache
    /// first and then send the whole block once.
    fn ucx_update_dynamics_settings(
        &mut self,
        channel: ChannelId,
        dynamics: &Dynamics,
    ) -> Result<(), Error> {
        let (idx, is_output) = match channel {
            ChannelId::Input(i) => (i, false),
            ChannelId::Output(i) => (i, true),
            ChannelId::Playback(_) => {
                return Err(Error::InvalidChannel(
                    "playback channels have no dynamics on the UCX".into(),
                ))
            }
        };
        if is_output {
            if idx >= self.output_settings.len() {
                return Err(Error::InvalidChannel(format!("output {idx}")));
            }
        } else if idx >= self.input_settings.len() {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        }
        let mut settings = if is_output {
            self.output_settings[idx]
        } else {
            self.input_settings[idx]
        };
        let d = dynamics.clamped();
        settings.dynamics.on = d.on;
        settings.dynamics.gain_tenths = (d.gain_db * 10.0).round() as i16;
        settings.dynamics.attack_ms = d.attack_ms;
        settings.dynamics.release_ms = d.release_ms;
        settings.dynamics.comp_threshold_tenths = (d.comp_threshold_db * 10.0).round() as i16;
        settings.dynamics.comp_ratio10 = (d.comp_ratio * 10.0).round() as u8;
        settings.dynamics.exp_threshold_tenths = (d.exp_threshold_db * 10.0).round() as i16;
        settings.dynamics.exp_ratio10 = (d.exp_ratio * 10.0).round() as u8;
        settings.auto_level.on = d.auto_level;
        settings.auto_level.max_gain_tenths = (d.auto_max_gain_db * 10.0).round() as u16;
        settings.auto_level.headroom_tenths = (d.auto_headroom_db * 10.0).round() as u16;
        settings.auto_level.rise_tenths = (d.auto_rise_s * 10.0).round() as u16;
        if is_output {
            self.output_settings[idx] = settings;
        } else {
            self.input_settings[idx] = settings;
        }
        Ok(())
    }

    /// Write the 12 dynamics / Auto Level registers of one hardware input
    /// or output.  The measured UCX block is `NN60..NN67` + `NN80..NN83`.
    fn ucx_write_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        self.ucx_update_dynamics_settings(channel, dynamics)?;
        let (idx, is_output) = match channel {
            ChannelId::Input(i) => (i, false),
            ChannelId::Output(i) => (i, true),
            ChannelId::Playback(_) => unreachable!("checked above"),
        };
        let settings = if is_output {
            self.output_settings[idx]
        } else {
            self.input_settings[idx]
        };
        let channel_no = if is_output {
            let dsp = ucx::output_pair_dsp(idx / 2)
                .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
            ucx::output_channel(dsp + idx % 2)
        } else {
            ucx::input_channel(idx)
        };
        let dyn_offsets = [
            (ucx::offset::DYN_ON, settings.dynamics.on as u16),
            (ucx::offset::DYN_GAIN, settings.dynamics.gain_tenths as u16),
            (ucx::offset::DYN_ATTACK, settings.dynamics.attack_ms),
            (ucx::offset::DYN_RELEASE, settings.dynamics.release_ms),
            (
                ucx::offset::COMP_THRESHOLD,
                settings.dynamics.comp_threshold_tenths as u16,
            ),
            (
                ucx::offset::COMP_RATIO,
                settings.dynamics.comp_ratio10 as u16,
            ),
            (
                ucx::offset::EXP_THRESHOLD,
                settings.dynamics.exp_threshold_tenths as u16,
            ),
            (ucx::offset::EXP_RATIO, settings.dynamics.exp_ratio10 as u16),
            (ucx::offset::AUTO_LEVEL_ON, settings.auto_level.on as u16),
            (
                ucx::offset::AUTO_LEVEL_MAX_GAIN,
                settings.auto_level.max_gain_tenths,
            ),
            (
                ucx::offset::AUTO_LEVEL_HEADROOM,
                settings.auto_level.headroom_tenths,
            ),
            (
                ucx::offset::AUTO_LEVEL_RISE_TIME,
                settings.auto_level.rise_tenths,
            ),
        ];
        let words: Vec<(u16, u16)> = dyn_offsets
            .into_iter()
            .map(|(off, value)| (ucx::channel_reg(channel_no, off), value))
            .collect();
        self.write_words(&words)
    }

    fn ucx_write_reverb(&self, reverb: &Reverb) -> Result<(), Error> {
        let words = [
            (0x3c00u16, reverb.on as u16),
            (
                0x3c01,
                crate::presets::algorithm_leaf_to_wire_gen(reverb.kind, self.reverb_fifteen_name())
                    as u16,
            ),
            (0x3c02, reverb.pre_delay_ms),
            (0x3c03, reverb.low_cut_hz),
            (
                0x3c04,
                (reverb.room_scale * 100.0).round().clamp(0.0, 65535.0) as u16,
            ),
            // Type-specific block: Attack/Hold/Release for the envelope
            // algorithms, Reverb Time/High Damp for the Space ones.
            (0x3c05, reverb.attack_ms),
            (0x3c06, reverb.hold_ms),
            (0x3c07, reverb.release_ms),
            (0x3c08, reverb.high_cut_hz),
            (0x3c09, reverb.reverb_time_ds),
            (0x3c0a, reverb.high_damp_hz),
            (0x3c0b, reverb.smoothness as u16),
            (0x3c0c, (reverb.volume_db * 10.0).round() as i16 as u16),
            (0x3c0d, reverb.width.round().clamp(0.0, 100.0) as u16),
        ];
        self.write_words(&words)
    }

    fn ucx_write_echo(&self, echo: &Echo) -> Result<(), Error> {
        let words = [
            (0x3c20u16, echo.on as u16),
            (0x3c21, echo.kind as u16),
            (0x3c22, echo.delay_ms / 10),
            (0x3c23, echo.feedback as u16),
            (0x3c24, echo.high_cut as u16),
            (0x3c25, (echo.volume_db * 10.0).round() as i16 as u16),
            (0x3c26, echo.width.round().clamp(0.0, 100.0) as u16),
        ];
        self.write_words(&words)
    }

    fn ucx_write_fx_return(&self, idx: usize, db: f32) -> Result<(), Error> {
        let pair = idx / 2;
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        let channel = ucx::output_channel(dsp + idx % 2);
        self.write_word(
            ucx::channel_reg(channel, ucx::offset::FX_RETURN),
            (db * 10.0).round() as i16 as u16,
        )
    }

    /// UCX stereo/mono mode.  Measured value 0 = mono; the stereo value is
    /// presumed 1.
    fn ucx_write_input_stereo(&self, idx: usize, linked: bool) -> Result<(), Error> {
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_STEREO),
            linked as u16,
        )
    }

    fn ucx_write_output_stereo(&self, idx: usize, linked: bool) -> Result<(), Error> {
        let pair = idx / 2;
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        let channel = ucx::output_channel(dsp + idx % 2);
        self.write_word(
            ucx::channel_reg(channel, ucx::offset::OUTPUT_STEREO),
            linked as u16,
        )
    }

    fn ucx_write_channel_settings(
        &self,
        idx: usize,
        is_output: bool,
        settings: &ChannelSettings,
    ) -> Result<(), Error> {
        let channel = if is_output {
            let dsp = ucx::output_pair_dsp(idx / 2)
                .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
            ucx::output_channel(dsp + idx % 2)
        } else {
            ucx::input_channel(idx)
        };
        let words: Vec<(u16, u16)> = settings
            .registers()
            .into_iter()
            .map(|(off, value)| (ucx::channel_reg(channel, off), value))
            .filter(|(reg, value)| {
                // At connect/restore TotalMix does not rewrite an output
                // EQ, dynamics or Auto Level block that the unit already
                // holds.  A same-value write here can leave the right
                // post-fader meter stale.  Changed values are still sent.
                !self.skip_unchanged_output_state
                    || !is_output
                    || self.pre_connect_words.get(reg).copied() != Some(*value)
            })
            .collect();
        self.write_words(&words)
    }

    fn ucx_write_clock(&self, clock: u16) -> Result<(), Error> {
        log::info!("UCX clock field write: {clock} (mask 0x0006)");
        self.vendor_out(protocol::req::SETTINGS, clock << 1, 0x0006)
    }

    fn ucx_control_bits(&self, value: u16, mask: u16) -> Result<(), Error> {
        self.vendor_out(protocol::req::SETTINGS, value, mask)
    }

    fn sync_input_eq(&mut self, idx: usize) {
        if !self.is_uc() {
            let key = self.reverb_product_and_version();
            if let Some(eq) = self.inputs.get(idx).and_then(|i| i.eq) {
                apply_eq_to_settings(&eq, &mut self.input_settings[idx], key);
            }
        }
    }

    fn sync_output_eq(&mut self, idx: usize) {
        if !self.is_uc() {
            let key = self.reverb_product_and_version();
            if let Some(eq) = self.outputs.get(idx).and_then(|o| o.eq) {
                apply_eq_to_settings(&eq, &mut self.output_settings[idx], key);
            }
        }
    }

    pub fn firmware(&self) -> u32 {
        self.info.firmware
    }

    /// Hardware-revision word (register `0x1c`), when the unit answered.
    pub fn hardware_revision(&self) -> Option<u32> {
        self.hw_revision
    }

    /// The (TMFX product id, DSP-software version word) pair for
    /// the reverb generation law. On the UCX the version word is
    /// the high byte of dump word `0x3f00` (the unit reports DSP
    /// SW 26 as `0x3f00 = 0x1a00`); before any dump arrives it
    /// holds the TMFX host constructor default 1000.
    pub fn reverb_product_and_version(&self) -> crate::device::GenerationKey {
        let product = match self.model {
            Model::Ucx => 6,
            Model::Uc => 3,
        };
        let version = self
            .state_words
            .get(&0x3f00)
            .map(|word| (word >> 8) as u16)
            .unwrap_or(1000);
        crate::device::GenerationKey { product, version }
    }

    /// Whether this unit speaks the current (15-name) reverb
    /// generation. See [`crate::presets::reverb_fifteen_name_generation`].
    pub fn reverb_fifteen_name(&self) -> bool {
        let key = self.reverb_product_and_version();
        crate::presets::reverb_fifteen_name_generation(key.product, key.version)
    }

    pub fn serial(&self) -> &str {
        &self.info.serial
    }

    pub fn hardware_volume(&self) -> Option<f32> {
        self.outputs.first().map(|o| o.volume)
    }

    /// Snapshot the UC values that have an on-demand readback or a queued
    /// front-panel event.  Returns `None` for the UCX, whose readback path
    /// is not implemented yet.
    /// The profile class's named dump words, when this unit's class
    /// reports its stored state as a word dump.
    fn word_dump_spec(&self) -> Option<crate::profile::WordDumpSpec> {
        match self.profile.startup_capture() {
            crate::profile::StartupCapture::WordDump(spec) => Some(spec),
            _ => None,
        }
    }

    /// Whether `words` satisfy this class's named completion words.
    fn dump_words_complete(&self, words: &HashMap<u16, u16>) -> bool {
        self.word_dump_spec()
            .is_some_and(|spec| dump_is_complete(words, &spec))
    }

    /// Request the unit's stored state as a word dump and return
    /// immediately. The unit does not send this dump spontaneously:
    /// the host writes the profile class's named request word after
    /// the state endpoint is running. The dump is then buffered by
    /// the kernel and arrives as ordinary state words. Normal event
    /// polling drains it; `startup_dump_complete` reports when the
    /// snapshot is ready. Completion is the class sentinel plus
    /// drained-batch stability, never elapsed time.
    pub fn begin_startup_state_dump(&mut self) -> Result<(), Error> {
        let Some(spec) = self.word_dump_spec() else {
            return Err(Error::Io(std::io::Error::other(
                "this unit's class has no word-dump startup transfer",
            )));
        };
        self.state_words.clear();
        self.pre_connect_words.clear();
        self.startup_dump_decoded = None;
        self.startup_dump_pending = true;
        self.startup_dump_started = Instant::now();
        self.startup_dump_last_len = 0;
        self.startup_dump_stable_polls = 0;
        self.startup_dump_spec = Some(spec);
        self.startup_dump_raw.clear();
        self.write_word(spec.request.0, spec.request.1)?;
        self.flush_write_batch()
    }

    pub fn startup_dump_pending(&self) -> bool {
        self.startup_dump_pending
    }

    pub fn startup_dump_complete(&self) -> bool {
        !self.startup_dump_pending
    }

    pub fn pre_connect_words(&self) -> &HashMap<u16, u16> {
        &self.pre_connect_words
    }

    /// The decoded startup dump, once a capture has finished. This
    /// is the intermediate store between the raw received stream
    /// and the populated data model.
    pub fn decoded_startup_dump(&self) -> Option<&super::dump::DecodedDump> {
        self.startup_dump_decoded.as_ref()
    }

    /// Apply the requested dump's link words to the model.
    ///
    /// The dump is the ground truth for the pair links at connect.  The model
    /// must know the real state before a saved link is applied, or a saved
    /// join looks like a no-op on a split unit (and the split survives the
    /// restore).  The dump is complete at this point; a timeout leaves the
    /// defaults untouched.
    /// Apply one live link word from the UCX state stream.
    fn apply_ucx_link_word(&mut self, addr: u16, value: u16) {
        if self.model != Model::Ucx {
            return;
        }
        let offset = (addr & 0xff) as u8;
        let index = (addr >> 8) as usize;
        if offset == ucx::offset::INPUT_STEREO && index < self.inputs.len() {
            let pair = index / 2;
            if self.settings.input_pair_link.len() <= pair {
                self.settings.input_pair_link.resize(pair + 1, true);
            }
            self.settings.input_pair_link[pair] = value != 0;
        } else if offset == ucx::offset::OUTPUT_STEREO {
            let block = index as u16;
            if let Some(pair) = super::dump::OUTPUT_BLOCKS
                .iter()
                .position(|candidate| *candidate == block)
            {
                if self.settings.output_link.len() <= pair {
                    self.settings.output_link.resize(pair + 1, true);
                }
                self.settings.output_link[pair] = value != 0;
            }
        }
    }

    fn apply_ucx_dump_links(&mut self) {
        let Some(spec) = self.word_dump_spec() else {
            return;
        };
        if !dump_is_complete(&self.pre_connect_words, &spec) {
            return;
        }
        for pair in 0..9 {
            let input = self
                .pre_connect_words
                .get(&(((pair as u16 * 2) << 8) | 0x02))
                .copied()
                .unwrap_or(1)
                != 0;
            if self.settings.input_pair_link.len() <= pair {
                self.settings.input_pair_link.resize(pair + 1, true);
            }
            self.settings.input_pair_link[pair] = input;

            let block = super::dump::OUTPUT_BLOCKS[pair];
            let output = self
                .pre_connect_words
                .get(&((block << 8) | 0x04))
                .copied()
                .unwrap_or(1)
                != 0;
            if self.settings.output_link.len() <= pair {
                self.settings.output_link.resize(pair + 1, true);
            }
            self.settings.output_link[pair] = output;
        }
    }

    fn finish_startup_dump(&mut self) {
        if !self.startup_dump_pending {
            return;
        }
        self.startup_dump_pending = false;
        self.pre_connect_words = self.state_words.clone();
        // Decode through the generalized intermediate before normal
        // operation. The raw words stay in `pre_connect_words`; the
        // decoded dump classifies them and extracts the version.
        self.startup_dump_decoded = self.startup_dump_spec.map(|spec| {
            // The profile class's decoder decides the capture
            // shape: the word-map class decodes the map; a packed
            // class decodes its retained raw stream in arrival
            // order. A packed class fed only through the word map
            // keeps the map decode (its matrix halves have already
            // collapsed upstream, as the decoder documents).
            use crate::profile::DumpDecoder;
            match spec.decoder {
                DumpDecoder::UcxUfx => super::dump::DecodedDump::decode_words(
                    spec.decoder,
                    self.pre_connect_words.clone(),
                    &spec,
                    self.profile.id.tmfx_product(),
                    self.inputs.len(),
                    self.outputs.len(),
                ),
                _ if !self.startup_dump_raw.is_empty() => {
                    super::dump::DecodedDump::decode_packed(
                        spec.decoder,
                        &self.startup_dump_raw,
                        &spec,
                        self.profile.id.tmfx_product(),
                        self.inputs.len(),
                        self.outputs.len(),
                    )
                }
                _ => super::dump::DecodedDump::decode_words(
                    spec.decoder,
                    self.pre_connect_words.clone(),
                    &spec,
                    self.profile.id.tmfx_product(),
                    self.inputs.len(),
                    self.outputs.len(),
                ),
            }
        });
        self.apply_ucx_dump_links();
        log::info!(
            "captured startup dump: {} words in {:?}",
            self.pre_connect_words.len(),
            self.startup_dump_started.elapsed()
        );
    }

    /// Apply a REG1 mirror word from the requested dump or live state stream.
    /// The unit reports clock source, rate index, word-clock single speed,
    /// termination, optical format and SPDIF professional here.
    fn apply_ucx_global_word(&mut self, addr: u16, value: u16) {
        match addr {
            0x3d20 => {
                // Not a reliable clock-source mirror: changing the clock
                // through the options word leaves this word unchanged. The
                // clock source comes from the options-word read form.
                log::debug!("UCX 0x3d20 = {value} (not the clock source)");
            }
            0x3d21 => {
                const RATES: [u32; 9] = [
                    32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 128_000, 176_400, 192_000,
                ];
                if let Some(rate) = RATES.get(value as usize) {
                    self.settings.sample_rate = *rate;
                    log::info!("UCX rate mirror 0x3d21 = {value} -> {rate} Hz");
                } else {
                    log::info!("UCX rate mirror 0x3d21 = {value} -> out of range");
                }
            }
            0x3d22 => {
                self.settings.word_clock_single_speed = value != 0;
                log::info!("UCX word-clock single-speed 0x3d22 = {value}");
            }
            0x3d40 => {
                self.settings.word_clock_termination = value != 0;
                log::info!("UCX word-clock termination 0x3d40 = {value}");
            }
            0x3d43 => {
                self.settings.standalone_midi = value != 0;
                log::info!("UCX standalone-MIDI gate 0x3d43 = {value}");
            }
            0x3d41 => {
                // The mirror follows options-word bit 10: 0 = ADAT,
                // 1 = SPDIF.
                self.settings.optical_out_spdif = value != 0;
                log::info!(
                    "UCX optical-format mirror 0x3d41 = {value} -> spdif={}",
                    value != 0
                );
            }
            0x3d42 => {
                self.settings.spdif_professional = value != 0;
                log::info!("UCX SPDIF-professional 0x3d42 = {value}");
            }
            _ => {}
        }
    }

    /// Decode an input-gain state word.  Inputs 1/2 use whole dB; inputs 3/4
    /// use 0.5 dB steps.
    pub(crate) fn ucx_gain_from_state(addr: u16, value: u16) -> Option<(usize, u32)> {
        let idx = ucx::input_gain_index(addr)?;
        let raw = value as u32;
        let (gain, max) = if idx < 2 {
            ((raw + 5) / 10, 65)
        } else {
            ((raw + 2) / 5, 24)
        };
        Some((idx, gain.min(max)))
    }

    /// Decode an output-volume state word into its internal output index and
    /// linear level.
    fn ucx_volume_from_state(addr: u16, value: u16) -> Option<(usize, f32)> {
        let idx = ucx::output_index_from_state(addr)?;
        Some((idx, ucx::tenths_to_linear(value)))
    }

    fn record_ucx_readable_word(&mut self, addr: u16, value: u16) {
        self.apply_ucx_global_word(addr, value);
        if let Some((idx, gain)) = Self::ucx_gain_from_state(addr, value) {
            self.device_input_gain.insert(idx, gain);
            return;
        }
        if let Some((idx, volume)) = Self::ucx_volume_from_state(addr, value) {
            self.device_output_volume.insert(idx, volume);
        }
    }

    /// Load a scene into the model without writing any device words.  Used
    /// while the pre-connect dump is in flight, so the window can show the
    /// saved scene without contaminating the dump.
    pub fn load_scene_model(&mut self, scene: &Scene) -> Result<(), Error> {
        self.dry_run = true;
        let result = self.apply_scene(scene);
        self.dry_run = false;
        result
    }

    /// Apply a startup, reconnect or restore scene the way TotalMix does:
    /// output volume words that already match the pre-connect dump are
    /// left untouched.  Output mode words and every other register are
    /// still written normally.
    pub fn apply_scene_at_connect(&mut self, scene: &Scene) -> Result<(), Error> {
        let previous = self.skip_unchanged_output_state;
        self.skip_unchanged_output_state = true;
        let result = self.apply_scene(scene);
        self.skip_unchanged_output_state = previous;
        result
    }

    pub fn capture_state_dump(&mut self) -> Result<(), Error> {
        self.begin_startup_state_dump()?;
        let bound = self.capture_outer_bound();
        let started = std::time::Instant::now();
        while self.startup_dump_pending() {
            self.poll_events()?;
            if self.startup_dump_pending() {
                if bound.is_some_and(|limit| started.elapsed() >= limit) {
                    // The class liveness bound ended the wait without
                    // proof. This direct capture reports it as an
                    // error; the shared startup law keeps the partial
                    // words and marks them incomplete instead.
                    return Err(Error::Io(std::io::Error::other(
                        "state dump capture exceeded its outer bound",
                    )));
                }
                self.wait_for_connect_capture()?;
            }
        }
        Ok(())
    }

    /// Raw state words from the last capture or live state word.
    pub fn state_words(&self) -> &HashMap<u16, u16> {
        &self.state_words
    }

    pub fn readable_state(&self) -> Option<ReadableState> {
        if !self.is_uc() && self.model != Model::Ucx {
            return None;
        }
        let mut input_gain: Vec<(usize, u32)> = self
            .device_input_gain
            .iter()
            .map(|(&i, &g)| (i, g))
            .collect();
        let mut output_volume: Vec<(usize, f32)> = self
            .device_output_volume
            .iter()
            .map(|(&i, &v)| (i, v))
            .collect();
        if !self.is_uc() {
            let dump_ready = self.dump_words_complete(&self.state_words);
            if !dump_ready {
                return Some(ReadableState {
                    from_word_dump: true,
                    input_gain,
                    output_volume,
                    ..ReadableState::default()
                });
            }
            // The requested full dump is the preamp-readback source.  It
            // carries 48 V/Level, Inst, AutoSet and the output references
            // that the sparse running stream does not report.
            input_gain.clear();
            output_volume.clear();
            let mut phantom = [false; 2];
            let mut instrument = [false; 2];
            let mut input_level = [None; 4];
            let mut input_autoset = [false; 4];
            for idx in 0..4 {
                let base = (idx as u16) << 8;
                if let Some(&word) = self.state_words.get(&(base | 0x07)) {
                    let raw = word as u32;
                    let gain = if idx < 2 {
                        ((raw + 5) / 10).min(65)
                    } else {
                        ((raw + 2) / 5).min(24)
                    };
                    input_gain.push((idx, gain));
                }
                if let Some(&word) = self.state_words.get(&(base | 0x08)) {
                    if idx < 2 {
                        phantom[idx] = word & 1 != 0;
                    } else {
                        input_level[idx] = InputLevel::from_code(word);
                    }
                }
                if let Some(&word) = self.state_words.get(&(base | 0x09)) {
                    if (2..4).contains(&idx) {
                        instrument[idx - 2] = word != 0;
                    }
                }
                if let Some(&word) = self.state_words.get(&(base | 0x0a)) {
                    input_autoset[idx] = word != 0;
                }
            }
            for idx in 0..self.outputs.len() {
                if let Some(reg) = Self::ucx_output_reg(idx, ucx::offset::MUTE_OR_FADER) {
                    if let Some(&word) = self.state_words.get(&reg) {
                        output_volume.push((idx, ucx::tenths_to_linear(word)));
                    }
                }
            }
            let mut output_ref = Vec::new();
            for idx in 0..self.outputs.len() {
                if let Some(reg) = Self::ucx_output_reg(idx, ucx::offset::OUTPUT_REF_LEVEL) {
                    if let Some(&word) = self.state_words.get(&reg) {
                        output_ref.push((idx, word));
                    }
                }
            }
            return Some(ReadableState {
                from_word_dump: true,
                phantom,
                instrument,
                input_level,
                input_autoset,
                input_ref_58: self.state_words.get(&0x0407).copied(),
                output_ref,
                input_gain,
                output_volume,
                dump_ready: true,
                ..ReadableState::default()
            });
        }
        input_gain.sort_unstable_by_key(|(i, _)| *i);
        output_volume.sort_unstable_by_key(|(i, _)| *i);
        Some(ReadableState {
            from_word_dump: false,
            clock_source: self.settings.clock_source.clone(),
            optical_out_spdif: self.settings.optical_out_spdif,
            spdif_professional: self.settings.spdif_professional,
            word_clock_termination: self.settings.word_clock_termination,
            standalone_midi: self.settings.standalone_midi,
            word_clock_single_speed: self.settings.word_clock_single_speed,
            line_out_ref: self.settings.line_out_ref,
            line_in_ref: self.settings.line_in_ref,
            phones_ref: self.settings.phones_ref,
            phantom: [
                self.inputs.first().map(|i| i.phantom).unwrap_or(false),
                self.inputs.get(1).map(|i| i.phantom).unwrap_or(false),
            ],
            pad: [
                self.inputs.get(2).map(|i| i.pad).unwrap_or(false),
                self.inputs.get(3).map(|i| i.pad).unwrap_or(false),
            ],
            instrument: [
                self.inputs.get(2).map(|i| i.instrument).unwrap_or(false),
                self.inputs.get(3).map(|i| i.instrument).unwrap_or(false),
            ],
            input_gain,
            output_volume,
            ..ReadableState::default()
        })
    }

    fn write_uc_reference(&mut self, shift: u16, code: u16) -> Result<(), Error> {
        let d = self.vendor_in(protocol::req::LEVELS, 0, 0, 4)?;
        if d.len() < 4 {
            return Err(Error::Io(std::io::Error::other(
                "short 0x17 read while changing a reference level",
            )));
        }
        let mut word = u32::from_le_bytes([d[0], d[1], d[2], d[3]]) as u16;
        word &= !(0x3 << shift);
        word |= (code & 0x3) << shift;
        self.vendor_out(protocol::req::LEVELS, word, 0x0fc0)?;
        self.apply_uc_levels(word as u32);
        Ok(())
    }

    /// The UCX settings word (`0x10` / wIndex 1487), composed from the model.
    /// Measured bits (H69–H101), and no others were ever observed:
    /// bits 1–2 clock source, `0x008` word-clock input termination, `0x040`
    /// word-clock out single speed, `0x080` SPDIF professional, `0x100`
    /// EQ + D for record *disabled* (active low), `0x400` optical out ADAT
    /// (0 = SPDIF).
    fn ucx_options_word(&self) -> u16 {
        // Index 1487 is a full-word update: leave the clock source in place
        // when an unrelated option is toggled.
        let clock = match self.settings.clock_source.as_str() {
            "SPDIF Coaxial" | "SPDIF" => 1,
            "Optical" | "ADAT" => 2,
            "Word Clock" => 3,
            _ => 0,
        };
        let mut word = (clock & 0x3) << 1;
        if self.settings.word_clock_termination {
            word |= 0x0008;
        }
        if self.settings.word_clock_single_speed {
            word |= 0x0040;
        }
        if self.settings.spdif_professional {
            word |= 0x0080;
        }
        if !self.settings.eq_for_record {
            word |= 0x0100;
        }
        if self.settings.optical_out_spdif {
            word |= 0x0400;
        }
        word
    }

    fn ucx_write_options(&self) -> Result<(), Error> {
        self.vendor_out(protocol::req::SETTINGS, self.ucx_options_word(), 1487)
    }

    /// UC Gain-tab Line In reference: 0 Lo Gain, 1 +4 dBu, 3 −10 dBV.
    pub fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        self.write_uc_reference(8, code)
    }

    /// UC Gain-tab Line Out reference: 1 −10 dBV, 2 Hi Gain, 3 +4 dBu.
    pub fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        if self.is_uc() {
            return self.write_uc_reference(6, code);
        }
        // UCX: one control, three output pairs (0 = −10 dBV, 1 = +4 dBu,
        // 2 = Hi Gain).
        for reg in [0x1208, 0x1308, 0x1408, 0x1508, 0x1608, 0x1708] {
            if self.skip_unchanged_output_state
                && self.pre_connect_words.get(&reg).copied() == Some(code)
            {
                continue;
            }
            self.write_word(reg, code)?;
        }
        self.settings.line_out_ref = code;
        Ok(())
    }

    /// UC Gain-tab Phones reference: 1 Hi Gain, 2 −10 dBV, 3 +4 dBu.
    pub fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        if self.is_uc() {
            return self.write_uc_reference(10, code);
        }
        // UCX: the Phones/Main pair has its own reference (`0x1808`).
        for reg in [0x1808, 0x1908] {
            if self.skip_unchanged_output_state
                && self.pre_connect_words.get(&reg).copied() == Some(code)
            {
                continue;
            }
            self.write_word(reg, code)?;
        }
        self.settings.phones_ref = code;
        Ok(())
    }

    /// UCX Line In reference for inputs 5–8: one shared group (`0x0407` to
    /// `0x0707`), 0 = −10 dBV.
    pub fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Line In 5-8 reference does not exist on the UC".into(),
            ));
        }
        for reg in [0x0407, 0x0507, 0x0607, 0x0707] {
            self.write_word(reg, code)?;
        }
        self.settings.line_in_ref_58 = code;
        Ok(())
    }

    pub fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        self.settings.spdif_professional = on;
        if self.is_uc() {
            self.uc_write_options()
        } else {
            self.ucx_write_options()
        }
    }

    pub fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_single_speed = on;
        if self.is_uc() {
            self.uc_write_options()
        } else {
            self.ucx_write_options()
        }
    }

    /// Word-clock input termination: bit 0 of the UC options word,
    /// `0x008` in the UCX one.
    pub fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        // The earlier UC board (firmware below 138) sets termination
        // with a rear mechanical switch; options bit 0 is inert
        // there, so no direct caller may write it either. The
        // capability gate in `capabilities()` hides the row on the
        // same revision test.
        if self.is_uc() && self.firmware() < 138 {
            return Err(Error::InvalidChannel(
                "word clock termination is a rear mechanical switch on this UC revision".into(),
            ));
        }
        self.settings.word_clock_termination = on;
        if self.is_uc() {
            self.uc_write_options()
        } else {
            self.ucx_write_options()
        }
    }

    /// Standalone-MIDI gate: word `0x3d43` on the UCX only. The unit
    /// firmware then executes a Mackie surface on DIN itself.
    pub fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        if self.model != Model::Ucx {
            return Err(Error::InvalidChannel(
                "standalone MIDI writes are not decoded for this backend".into(),
            ));
        }
        self.write_word(0x3d43, u16::from(on))?;
        self.settings.standalone_midi = on;
        Ok(())
    }

    /// Mark one hardware output as a Talkback receiver.  The flag is
    /// host-side; it only changes which outputs [`Self::set_talkback_with`]
    /// rewrites.
    pub fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        if output >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output {output}")));
        }
        let pair = output / 2;
        let linked = self.output_linked(pair);
        let left = pair * 2;
        let right = left + 1;
        let value = if linked && output == right {
            self.outputs[left].talkback
        } else {
            on
        };
        if linked {
            self.outputs[left].talkback = value;
            self.outputs[right].talkback = value;
        } else {
            self.outputs[output].talkback = value;
        }
        if self.talkback_active {
            let config = self.talkback_config;
            self.set_talkback_with(false, &config)?;
            self.set_talkback_with(true, &config)?;
        }
        Ok(())
    }

    /// Toggle Talkback using the measured UCX rewrite.
    ///
    /// The source route uses the host configuration; active sends into
    /// receiving outputs use Talkback Dim, active sends into Main use
    /// Listenback Dim, and the affected FX returns are muted.  Every word
    /// replaced by the activation is saved and written back on release.
    pub fn set_talkback_with(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        if self.is_uc() {
            return self.uc_set_talkback_with(on, config);
        }
        let result = self.set_talkback_with_ucx(on, config);
        self.settings.talkback_active = self.talkback_active;
        result
    }

    fn set_talkback_with_ucx(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        if on == self.talkback_active {
            if !on {
                return Ok(());
            }
            // Already engaged: run the OFF burst with the stored config
            // and re-engage below with the new config, instead of
            // dropping a dim/source change made while Talkback is on.
            let stored = self.talkback_config;
            self.execute_talkback_steps(&totalcontrol_protocol::UCXUFX_TALKBACK_OFF.steps, &stored)?;
            self.talkback_active = false;
        }
        if !on {
            self.execute_talkback_steps(&totalcontrol_protocol::UCXUFX_TALKBACK_OFF.steps, config)?;
            self.talkback_active = false;
            return Ok(());
        }
        self.talkback_config = *config;

        // Source None is the reference app's "no activation burst" case.
        if config.source.is_none() {
            self.talkback_active = true;
            self.talkback_saved = Some(Vec::new());
            return Ok(());
        }

        let source = config.source.unwrap();
        if source >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("talkback input {source}")));
        }
        self.execute_talkback_steps(&totalcontrol_protocol::UCXUFX_TALKBACK_ON.steps, config)
    }

    /// Execute a talkback sequence's steps (UCX class). Guards and the
    /// no-burst cases live in `set_talkback_with`; this runs only the
    /// burst assembly and restore steps of `UCXUFX_TALKBACK_ON`/`OFF`.
    fn execute_talkback_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        config: &TalkbackConfig,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::{DimSource, Step};
        let mut edits: Vec<(u16, u16, u16)> = Vec::new();
        fn push_edit(edits: &mut Vec<(u16, u16, u16)>, addr: u16, old: u16, new: u16) {
            // Fader records deliberately use the same address twice (level
            // then pan), so do not coalesce by address.
            edits.push((addr, old, new));
        }

        fn source_block(
            this: &Fireface,
            edits: &mut Vec<(u16, u16, u16)>,
            output: usize,
            input: usize,
        ) {
            let pair = output / 2;
            let Some(dsp) = ucx::output_pair_dsp(pair) else {
                return;
            };
            let dsp = dsp + output % 2;
            let volume = this
                .inputs
                .get(input)
                .and_then(|ch| ch.volumes.get(pair))
                .copied()
                .unwrap_or(0.0);
            if volume <= 0.0 {
                return;
            }
            let pan = this
                .inputs
                .get(input)
                .and_then(|ch| ch.pans.get(pair))
                .copied()
                .unwrap_or(0);
            let level = ucx::fader_level(ucx::MINUS_INF_TENTHS);
            let pan_word = ucx::fader_pan(pan as i16);
            // TotalMix's measured source split is 0.700 per side at
            // centre, not the 0.7071 used by the width matrix.
            let matrix = ucx::matrix_gain(volume as f64 * 0.7);
            let level_addr = ucx::fader_table_reg(dsp as u8, input);
            push_edit(edits, level_addr, level, level);
            push_edit(edits, level_addr, pan_word, pan_word);
            let matrix_addr = ucx::matrix_reg(dsp as u8, Source::Input(input));
            push_edit(edits, matrix_addr, 0, matrix);
        }

        fn add_sends(
            this: &Fireface,
            edits: &mut Vec<(u16, u16, u16)>,
            output: usize,
            dim_db: f32,
        ) {
            let pair = output / 2;
            let Some(dsp) = ucx::output_pair_dsp(pair) else {
                return;
            };
            let dsp = dsp + output % 2;
            let factor = 10f64.powf((dim_db as f64) / 20.0).clamp(0.0, 1.0);
            if factor >= 0.999 {
                return;
            }
            // `matrix_cell` addresses the display/DSP matrix block.  The
            // source volume is still indexed by output pair because that is
            // how the per-pair channel model stores it.
            let model_block = dsp;
            for (idx, ch) in this.inputs.iter().enumerate() {
                let gain = this
                    .cell_gain(ChannelId::Input(idx), model_block)
                    .unwrap_or(0.0);
                if gain != 0.0 {
                    let addr = ucx::matrix_reg(dsp as u8, Source::Input(ch.id));
                    push_edit(
                        edits,
                        addr,
                        ucx::matrix_gain(gain as f64),
                        ucx::matrix_gain(gain as f64 * factor),
                    );
                }
            }
            for (idx, ch) in this.playbacks.iter().enumerate() {
                let gain = this
                    .cell_gain(ChannelId::Playback(idx), model_block)
                    .unwrap_or(0.0);
                if gain != 0.0 {
                    let addr = ucx::matrix_reg(dsp as u8, Source::Playback(ch.id));
                    push_edit(
                        edits,
                        addr,
                        ucx::matrix_gain(gain as f64),
                        ucx::matrix_gain(gain as f64 * factor),
                    );
                }
            }
        }

        let source = config.source.unwrap_or(0);
        let main_pair = self.settings.main_out;
        let receivers: Vec<usize> = (0..BLOCKS)
            .filter(|&output| self.outputs.get(output).is_some_and(|out| out.talkback))
            .collect();
        let main_outputs: Vec<usize> = main_pair
            .map(|pair| vec![pair * 2, pair * 2 + 1])
            .unwrap_or_default();
        for step in steps {
            match step {
                Step::CaptureUndo => edits.clear(),
                Step::DimActiveSends { receivers: is_receivers, dim } => {
                    let dim_db = match dim {
                        DimSource::Talkback => config.dim_db,
                        DimSource::Listenback => config.listenback_dim_db,
                    };
                    let targets = if *is_receivers { &receivers } else { &main_outputs };
                    for &output in targets {
                        add_sends(self, &mut edits, output, dim_db);
                    }
                }
                Step::RouteSource { receivers: is_receivers } => {
                    if *is_receivers {
                        if config.listenback != Some(source) {
                            for &output in &receivers {
                                source_block(self, &mut edits, output, source);
                            }
                        }
                    } else if let Some(listen) = config.listenback {
                        if listen != source {
                            for &output in &main_outputs {
                                source_block(self, &mut edits, output, listen);
                            }
                        }
                    }
                }
                Step::MuteFxReturns => {
                    let mut fx_outputs = receivers.clone();
                    fx_outputs.extend(main_outputs.iter().copied());
                    fx_outputs.sort_unstable();
                    fx_outputs.dedup();
                    for output in fx_outputs {
                        let Some(out) = self.outputs.get(output) else {
                            continue;
                        };
                        let old =
                            (out.fx_return_db.clamp(-65.0, 6.0) * 10.0).round() as i16 as u16;
                        let pair = output / 2;
                        let dsp = ucx::output_pair_dsp(pair).ok_or_else(|| {
                            Error::InvalidChannel(format!("output {output}"))
                        })?;
                        let addr = ucx::channel_reg(
                            ucx::output_channel(dsp + output % 2),
                            ucx::offset::FX_RETURN,
                        );
                        push_edit(&mut edits, addr, old, 0xfd76);
                    }
                }
                Step::SetMonitorFlag(bit) => {
                    let old_flag = (self.settings.mono as u16) << 1
                        | ((self.settings.external_input as u16) << 5);
                    push_edit(&mut edits, 0x3f9e, old_flag, old_flag | bit);
                }
                Step::SubmitBurst => {
                    let old: Vec<(u16, u16)> =
                        edits.iter().map(|(a, o, _)| (*a, *o)).collect();
                    let new: Vec<(u16, u16)> =
                        edits.iter().map(|(a, _, n)| (*a, *n)).collect();
                    self.talkback_saved = Some(old);
                    self.talkback_active = true;
                    self.write_words(&new)?;
                }
                Step::RestoreUndo => {
                    if let Some(saved) = self.talkback_saved.take() {
                        self.write_words(&saved)?;
                    }
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in a talkback sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Compatibility entry point for callers that have no Control Room
    /// configuration yet.  A missing source deliberately produces no burst.
    pub fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        self.set_talkback_with(on, &TalkbackConfig::default())
    }

    /// Toggle M/S processing on a linked input pair.  The UC writes the
    /// matrix only; the UCX also writes `NN05` on both channels.
    /// Toggle record enable on one hardware input (`0xNN03`).
    pub fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        }
        if let Some(input) = self.inputs.get_mut(idx) {
            input.record = on;
        }
        if self.is_uc() {
            return Ok(());
        }
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_RECORD),
            on as u16,
        )
    }

    /// Toggle M/S processing on one input.  M/S is stored per channel with
    /// no pair-state gate: a split pair member accepts its own write.  A
    /// linked pair mirrors the value to the partner and recomputes the pair
    /// send matrix; a split member rewrites its own sends through the
    /// per-channel send law.
    pub fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        }
        let base = idx & !1;
        let other = base ^ 1;
        let linked = other < self.inputs.len() && self.input_pair_linked(base / 2);
        self.inputs[idx].ms_proc = on;
        if linked {
            self.inputs[other].ms_proc = on;
        }
        if !self.is_uc() {
            self.write_word(
                ucx::channel_reg(ucx::input_channel(idx), ucx::offset::MS_PROC),
                on as u16,
            )?;
            if linked {
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(other), ucx::offset::MS_PROC),
                    on as u16,
                )?;
            }
        }
        if linked {
            for pair in 0..PAIRS {
                self.write_input_pair(base, pair)?;
            }
        } else if other < self.inputs.len() {
            for pair in 0..PAIRS {
                self.write_input_send(idx, pair)?;
            }
        }
        Ok(())
    }

    /// Toggle M/S processing on one software-playback channel.  Stored per
    /// channel with no pair-state gate; a linked pair mirrors to the partner.
    /// There is no device register: the affected routings are rewritten.
    pub fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.playbacks.len() {
            return Err(Error::InvalidChannel(format!("playback {idx}")));
        }
        let base = idx & !1;
        let other = base ^ 1;
        let linked = other < self.playbacks.len() && self.playback_linked(base / 2);
        self.playbacks[idx].ms_proc = on;
        if linked {
            self.playbacks[other].ms_proc = on;
        }
        if linked {
            for pair in 0..PAIRS {
                self.write_playback_pair(base, pair)?;
            }
        } else if other < self.playbacks.len() {
            for pair in 0..PAIRS {
                self.write_playback_send(idx, pair)?;
            }
        }
        Ok(())
    }

    /// The matrix sign of one playback source: -1 while its phase flag
    /// is on.  Applied after the routing record, which keeps the
    /// unsigned level for readouts.
    fn playback_phase_sign(&self, idx: usize) -> f32 {
        if self.playbacks.get(idx).is_some_and(|c| c.phase) {
            -1.0
        } else {
            1.0
        }
    }

    /// Store one playback channel's phase flag and rewrite its sends
    /// with the negated coefficients.  Each side is independent; a
    /// linked pair rewrites the full 2x2 so the partner's row follows.
    pub fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.playbacks.len() {
            return Err(Error::InvalidChannel(format!("playback {idx}")));
        }
        self.playbacks[idx].phase = on;
        // The FX send negates by the same flag; rewrite it so the
        // change lands there too (the UC has no FX send to rewrite).
        if !self.is_uc() {
            let fx = self.playbacks[idx].fx_send_db;
            self.set_channel_fx_send(ChannelId::Playback(idx), fx)?;
        }
        let base = idx & !1;
        let other = base ^ 1;
        if other < self.playbacks.len() && self.playback_linked(base / 2) {
            for pair in 0..PAIRS {
                self.write_playback_pair(base, pair)?;
            }
        } else {
            for pair in 0..PAIRS {
                self.write_playback_send(idx, pair)?;
            }
        }
        Ok(())
    }

    /// Re-apply the readable/queued device values after the user chooses
    /// "Device -> TotalControl".  Unreadable matrix, master, loopback and mute
    /// values stay at the TotalControl scene.
    pub fn restore_readable(&mut self, state: &ReadableState) -> Result<(), Error> {
        if !self.is_uc() {
            if state.dump_ready {
                for i in 0..2 {
                    self.set_phantom(i, state.phantom[i])?;
                    self.set_autoset(i, state.input_autoset[i])?;
                }
                for (slot, i) in (2..4).enumerate() {
                    self.set_instrument(i, state.instrument[slot])?;
                    if let Some(level) = state.input_level[i] {
                        self.set_input_level(i, level)?;
                    }
                }
                for &(idx, gain) in &state.input_gain {
                    self.set_gain(idx, gain)?;
                }
                if let Some(code) = state.input_ref_58 {
                    self.set_line_in_ref_58(code)?;
                }
                if let Some((_, code)) = state.output_ref.iter().find(|(idx, _)| *idx == 0) {
                    self.set_phones_ref(*code)?;
                }
                if let Some((_, code)) = state.output_ref.iter().find(|(idx, _)| *idx == 2) {
                    self.set_line_out_ref(*code)?;
                }
            }
            for &(idx, volume) in &state.output_volume {
                self.set_volume(ChannelId::Output(idx), 0, volume)?;
            }
            return Ok(());
        }
        if !state.clock_source.is_empty() {
            self.set_clock_source(&state.clock_source)?;
        }
        self.set_optical_out_format(state.optical_out_spdif)?;
        self.settings.spdif_professional = state.spdif_professional;
        self.uc_write_options()?;
        for i in 0..2 {
            self.set_phantom(i, state.phantom[i])?;
        }
        for (slot, i) in (2..4).enumerate() {
            self.set_pad(i, state.pad[slot])?;
            self.set_instrument(i, state.instrument[slot])?;
        }
        for &(idx, gain) in &state.input_gain {
            self.set_gain(idx, gain)?;
        }
        for &(idx, volume) in &state.output_volume {
            self.set_volume(ChannelId::Output(idx), 0, volume)?;
        }
        Ok(())
    }

    pub fn playback_meters(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.playbacks.len())
                    .map(|i| self.meters.playback(i))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.playbacks.len())
                    .map(|i| self.uc_meters.playback_rms(i))
                    .collect(),
            ),
        }
    }

    pub fn output_meters(&self, post: bool) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.outputs.len())
                    .map(|i| self.meters.output(i, post))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.outputs.len())
                    .map(|i| {
                        let rms = self.uc_meters.output_rms[i];
                        // The device RMS word already includes the row fader.
                        // A muted row reads silence in the display.
                        if post && self.outputs[i].mute {
                            0.0
                        } else {
                            rms
                        }
                    })
                    .collect(),
            ),
        }
    }

    /// Device peak words, in the same channel order as the power meters.
    /// A mixer meter is a peak meter: the power word is mean square (RMS),
    /// which reads several dB lower than the peak for music.
    pub fn input_peaks(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.inputs.len())
                    .map(|i| self.meters.input_peak(i))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.inputs.len())
                    .map(|i| self.uc_meters.input_peak(i))
                    .collect(),
            ),
        }
    }

    /// Whether this unit's meter stream carries separate pre-effects and
    /// post-effects pages (the UCX five-page rotation).
    pub fn has_post_fx_tap(&self) -> bool {
        matches!(self.model, Model::Ucx)
    }

    /// Post-effects input power words (UCX input-A page).  `None` when the
    /// backend carries no separate post-effects tap.
    pub fn input_post_meters(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.inputs.len())
                    .map(|i| self.meters.input_post(i))
                    .collect(),
            ),
            Model::Uc => None,
        }
    }

    /// Post-effects input peak words, same order as [`Self::input_post_meters`].
    pub fn input_post_peaks(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.inputs.len())
                    .map(|i| self.meters.input_post_peak(i))
                    .collect(),
            ),
            Model::Uc => None,
        }
    }

    /// Device input RMS bars from the flag-page input bank.  `None` when the
    /// backend has no separate RMS feed; the caller falls back to the peak
    /// word.
    ///
    /// The UC flag-page power word is quantised to one power LSB, so a low
    /// signal can read zero.  When that happens the bar uses the peak
    /// word's sine equivalent (`peak / sqrt(2)`).
    pub fn input_rms_meters(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Uc => Some(
                (0..self.inputs.len())
                    .map(|i| {
                        let rms = self.uc_meters.input_rms(i);
                        let power = if rms > 0.0 {
                            rms
                        } else {
                            self.uc_meters.input_peak(i) * std::f32::consts::FRAC_1_SQRT_2
                        };
                        power
                    })
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Per-input OVR flags from the UC data page: the analog low-word event
    /// (gated by the global sample preference) and the digital over tag.
    pub fn input_ovr(&self) -> Option<Vec<bool>> {
        match self.model {
            Model::Uc => Some(
                (0..self.inputs.len())
                    .map(|i| self.uc_meters.input_ovr(i))
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    pub fn playback_peaks(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.playbacks.len())
                    .map(|i| self.meters.playback_peak(i))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.playbacks.len())
                    .map(|i| self.uc_meters.playback_peak(i))
                    .collect(),
            ),
        }
    }

    /// Per-playback consecutive-over counts from the UC meter page.  The
    /// device counts the samples above full scale itself; the LED gate is
    /// the device's count against the global OVR sample preference
    /// (default three), not a host-side count.
    pub fn playback_over_runs(&self) -> Option<Vec<u8>> {
        match self.model {
            Model::Uc => Some(
                (0..self.playbacks.len())
                    .map(|i| self.uc_meters.playback_over_run(i))
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Per-output consecutive-over counts from the UC meter page.
    pub fn output_over_runs(&self) -> Option<Vec<u8>> {
        match self.model {
            Model::Uc => Some(
                (0..self.outputs.len())
                    .map(|i| self.uc_meters.output_over_run(i))
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Per-output OVR flags from the UC meter page.  The LED gate moves to
    /// the device's own counter (`over_runs`); this flag is the record's
    /// over event per data page.
    pub fn output_ovr(&self) -> Option<Vec<bool>> {
        match self.model {
            Model::Uc => Some(
                (0..self.outputs.len())
                    .map(|i| self.uc_meters.output_ovr(i))
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Per-playback OVR flags from the UC meter page (the record's over
    /// event; the meter gate lives in `playback_over_runs`).
    pub fn playback_ovr(&self) -> Option<Vec<bool>> {
        match self.model {
            Model::Uc => Some(
                (0..self.playbacks.len())
                    .map(|i| self.uc_meters.playback_ovr(i))
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Device-side consecutive-over sample counts per playback channel.
    /// The LED gate is the device's count against FSCntOVR (default 3);
    /// no host-side sample counting is done.
    pub fn over_runs(&self, playback: bool) -> Option<Vec<u8>> {
        if playback {
            self.playback_over_runs()
        } else {
            self.output_over_runs()
        }
    }

    /// Red-band bar values (0..+6 dB) per playback row, per the device's
    /// verified counter law: the count's inverse gives the peak-over-dBFS
    /// inside the device's resolvable range (to about +1 dB), and past
    /// that the count's carry state holds the last known value (the
    /// host runs no estimate for the stream's exact amplitude).
    pub fn playback_over_levels(&self) -> Option<Vec<Option<f32>>> {
        match self.model {
            Model::Uc => Some(
                (0..self.playbacks.len())
                    .map(|i| {
                        let run = self.uc_meters.playback_over_run(i);
                        if run < protocol::UC_OVR_RUN_GATE {
                            return None;
                        }
                        protocol::uc_counter_over_db(run)
                            .map(|db| 10f32.powf(db / 20.0))
                            .or(Some(1.0))
                            .filter(|level| *level > 0.0)
                    })
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    /// Red-band bar values (0..+6 dB) per hardware output row.  Inside the
    /// device counter's resolvable range the bar takes the count's inverse
    /// law; past it (the carry state) the bar continues on the row's own
    /// written `0x1a` fader and routed matrix state — the documented
    /// estimate — gated by the device's over event.  TotalMix's global OVR
    /// sample preference default is the gate.
    pub fn output_over_levels(&self, post: bool) -> Option<Vec<Option<f32>>> {
        match self.model {
            Model::Uc => Some(
                (0..self.outputs.len())
                    .map(|i| {
                        let run = self.uc_meters.output_over_run(i);
                        if run < protocol::UC_OVR_RUN_GATE {
                            return None;
                        }
                        if let Some(db) = protocol::uc_counter_over_db(run) {
                            return Some(10f32.powf(db / 20.0));
                        }
                        // Carry state: the row's written fader and matrix value
                        // the level beyond the device's resolvable range.
                        Some(self.uc_output_estimated_rms(i, post).max(1.0))
                    })
                    .collect(),
            ),
            Model::Ucx => None,
        }
    }

    pub fn output_peaks(&self, post: bool) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.outputs.len())
                    .map(|i| self.meters.output_peak(i, post))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.outputs.len())
                    .map(|i| {
                        let peak = self.uc_meters.output_peak(i);
                        // The device peak word already includes the row fader.
                        // A muted row reads silence in the display.
                        if post && self.outputs[i].mute {
                            0.0
                        } else {
                            peak
                        }
                    })
                    .collect(),
            ),
        }
    }

    pub fn output_peaks_internal(&self, post: bool) -> Option<Vec<f32>> {
        let raw = self.output_peaks(post)?;
        Some(reorder_output_meters(&raw, self.profile.output_order()))
    }

    pub fn fx_peaks(&self) -> Option<[f32; 2]> {
        match self.model {
            Model::Ucx => Some([
                self.meters.fx_peak_level(false),
                self.meters.fx_peak_level(true),
            ]),
            Model::Uc => None,
        }
    }

    /// FX bus meters: `[send, return]`.
    pub fn fx_meters(&self) -> Option<[f32; 2]> {
        match self.model {
            Model::Ucx => Some([self.meters.fx(false), self.meters.fx(true)]),
            Model::Uc => None,
        }
    }

    /// FX bus overload flags: `[send, return]`.
    pub fn fx_overload(&self) -> Option<[bool; 2]> {
        match self.model {
            Model::Ucx => Some([
                self.meters.fx_peak_in >= 1 << 27,
                self.meters.fx_peak_out >= 1 << 27,
            ]),
            Model::Uc => None,
        }
    }

    /// Output meters in TotalControl's internal (Phones-first) channel order.
    /// The device reports them in display/DSP order (AN1/2 first), so the
    /// profile's display order maps each pair back.  Used by the GUI when
    /// the unit supplies real post-fader meters.
    /// Host-side power estimate used only for the red-band carry state
    /// above the device OVR counter's resolvable range.  The lower VU bar
    /// now uses the device header RMS for every output; this estimate is
    /// the power sum of every routed source's device level scaled by its
    /// matrix cell gain and the pair's own `0x1a` out fader.  Analog input
    /// records are peak values, so a sine-weighted peak/√2 stands in.
    fn uc_output_estimated_rms(&self, channel: usize, _post: bool) -> f32 {
        if self.outputs[channel].mute {
            return 0.0;
        }
        let mut power = 0.0f32;
        for source in 0..36 {
            let Some(source_channel) = Self::matrix_source_channel(source) else {
                continue;
            };
            let Some(gain) = self.cell_gain(source_channel, channel) else {
                continue;
            };
            if gain <= 0.0 {
                continue;
            }
            let level = match source_channel {
                ChannelId::Input(i) => {
                    self.uc_meters.level(self.uc_meters.input[i]) * 0.5f32.sqrt()
                }
                ChannelId::Playback(i) => self.uc_meters.playback_rms[i],
                ChannelId::Output(_) => continue,
            };
            let scaled = level * gain * self.outputs[channel].volume;
            power += scaled * scaled;
        }
        power.sqrt()
    }

    pub fn output_meters_internal(&self, post: bool) -> Option<Vec<f32>> {
        let raw = self.output_meters(post)?;
        Some(reorder_output_meters(&raw, self.profile.output_order()))
    }

    fn uc_status_event(&mut self, data: &[u8]) {
        if !self.is_uc() || data.len() < 4 {
            return;
        }
        // Byte 3 bit 7 is set on real front-panel events, for inputs and
        // outputs.  The kernel reports an output latch separately as EV_LATCH,
        // so bit 7 is not a reason to discard the frame.
        let chan = (data[3] & 0x1f) as usize;
        let raw = (data[2] & 0x7f) as u32;
        if chan <= 0x15 {
            log::debug!(
                "UC 0x8b channel={chan} value={raw} both={}",
                data[2] & 0x80 != 0
            );
        }
        if chan < 4 {
            let max = if chan < 2 { 65 } else { 36 };
            let gain = raw.min(max) as u32;
            // The UC inputs are individual mono channels.  An input event
            // changes the reported channel; byte 2 bit 7 is not an input
            // link bit.
            if let Some(input) = self.inputs.get_mut(chan) {
                // Inputs 1/2 report dB; inputs 3/4 report half-dB units,
                // which is exactly the model's raw gain representation.
                input.gain = Some(gain);
            }
            self.device_input_gain.insert(chan, gain);
            return;
        }
        if !(4..=21).contains(&chan) {
            return;
        }
        if let Some(until) = self.ignore_output_until {
            if Instant::now() < until {
                log::debug!("UC startup: ignoring queued output status channel={chan} value={raw}");
                return;
            }
        }
        let order = self.profile.output_order();
        let Some(idx) = uc::output_from_encoder(chan as u8, order) else {
            return;
        };
        let volume = uc::output_linear(raw as u8);
        if let Some(output) = self.outputs.get_mut(idx) {
            output.volume = volume;
        }
        self.device_output_volume.insert(idx, volume);
        // Bit 7 in the value byte means the unit applied the level to both
        // sides of the encoder pair.
        if data[2] & 0x80 != 0 {
            if let Some(output) = self.outputs.get_mut(idx ^ 1) {
                output.volume = volume;
            }
            self.device_output_volume.insert(idx ^ 1, volume);
        }
        self.uc_update_output_pair_balance(idx);
    }

    /// Recompute the pair balance from the two output volumes after a
    /// front-panel event.  A linked mixer strip shows the louder channel as
    /// its level and the linear amplitude difference as its balance.
    fn uc_update_output_pair_balance(&mut self, idx: usize) {
        let left = idx & !1;
        let right = left | 1;
        if right < self.outputs.len() {
            let balance =
                output_balance_from_volumes(self.outputs[left].volume, self.outputs[right].volume);
            self.outputs[left].balance = balance;
            self.outputs[right].balance = balance;
        }
    }

    /// Whether this unit takes the 802 generation >= 0x14 branch:
    /// product 10 (Fireface 802 profile) with the `0x3f00` high byte
    /// (generation, stored by the dump/live cycle) at or above 0x14.
    /// That branch carries only the encoder byte in `0x3f03` (not
    /// negated) and the keys as a 16-bit mask in `0x3f06`.
    fn simplearc_802_active(&self) -> bool {
        if self.profile.id != crate::profile::ProfileId::Fireface802 {
            return false;
        }
        let generation = self
            .state_words
            .get(&0x3f00)
            .map(|word| (word >> 8) as u16)
            .unwrap_or(0);
        generation >= 0x14
    }

    /// Decode one SimpleARC word (`0x3f03`, original ARC on the REMOTE
    /// jack) and hand its edges to the shared ProgramKeys executor.
    /// Layout decoded from TotalMix FX Windows 2.1 (`FUN_1400484d0`):
    /// bits 8..15 signed encoder delta (UCX law host-negates), bits
    /// 1..7 key mask, bit 0 clears the device-bank encoder function.
    /// On the 802 variant only the encoder byte is applied, as-is.
    fn apply_simplearc_word(&mut self, value: u16) {
        if self.is_uc() {
            return;
        }
        let mut keys = std::mem::take(&mut self.program_keys);
        if self.simplearc_802_active() {
            keys.apply_forwarded_encoder(self, (value >> 8) as u8 as i8);
        } else {
            keys.apply_device_word(self, value);
        }
        self.program_keys = keys;
    }

    /// Decode one forwarded ARC USB key mask (`0x3f06`, 802 generation
    /// >= 0x14) into the shared executor's PC bank.  Other products do
    /// not carry this word.
    fn apply_simplearc_pc_mask(&mut self, value: u16) {
        if self.is_uc() || !self.simplearc_802_active() {
            return;
        }
        let mut keys = std::mem::take(&mut self.program_keys);
        keys.apply_pc_mask(self, value);
        self.program_keys = keys;
    }


    /// One packed stream word of a pending startup capture. The
    /// raw word is retained verbatim in arrival order; a
    /// parity-valid word also joins the unpacked word map the
    /// completion check reads. Words outside a pending capture
    /// are not retained: live packed events belong to the future
    /// backend's live path, which does not exist yet.
    fn apply_packed_startup_word(&mut self, word: u32) {
        if !self.startup_dump_pending {
            return;
        }
        self.startup_dump_raw.push(word);
        if let Some((addr, value)) = super::dump::unpack_packed_word(word) {
            self.state_words.insert(addr, value);
        }
    }

    fn apply_ucx_state_word(&mut self, addr: u16, value: u16) {
        self.state_words.insert(addr, value);
        self.apply_ucx_global_word(addr, value);
        if self.startup_dump_pending {
            // Pre-connect snapshot only.  Do not let late dump words
            // overwrite the scene loaded into the model.  Runtime monitor
            // leaves that survive a scene load are seeded from the unit
            // even while the rest of the dump is only recorded.  Mono is
            // seeded for the same reason: the load's Mono op submits only
            // on a model change, so an unseeded model would leave a
            // unit-side Mono in place when the chosen document turns it
            // off.
            if addr == 0x3d00 {
                // The word carries the DSP pair index of the active
                // monitor pair (see `internal_pair_from_dsp_pair`): the
                // Main pair while Speaker B is off, the Speaker B pair
                // while it is on. Speaker B on/off itself has no register
                // and is not named by the word, so only the Main
                // assignment is seeded from it; the Speaker B state and
                // assignment stay host state.
                if let Some(pair) = ucx::internal_pair_from_dsp_pair(value as usize) {
                    self.settings.main_out = Some(pair);
                }
            }
            if addr == ucx::global::DIM {
                // Dump walk arms: -1/0 seed dim off, 1/2 seed dim on.
                self.settings.dim = value == 1 || value == 2;
            }
            if addr == ucx::global::DIM_LEVEL {
                self.settings.dim_amount_db = value as i16 as f32 / 10.0;
            }
            if addr == ucx::global::MONITOR_FLAGS {
                self.settings.mono = value & 0x0002 != 0;
            }
            if addr == ucx::global::MUTE_ENABLE {
                self.settings.output_mute_enable = value != 0;
            }
            self.record_ucx_readable_word(addr, value);
            // No word terminates the upload: the class completion
            // sentinel ends the monitor/clock family and the status
            // family follows it.
            // `poll_events` finishes the snapshot once the word set is
            // complete and no poll adds a new distinct address.
            return;
        }
        self.apply_ucx_link_word(addr, value);
        if let Some((idx, gain)) = Self::ucx_gain_from_state(addr, value) {
            if let Some(input) = self.inputs.get_mut(idx) {
                input.gain = Some(gain);
            }
            // The odd channel is the right side of the pair.  Keep the
            // left channel's `gain_right` alias in step so the GUI can show
            // both gains of a linked pair.
            if idx % 2 == 1 {
                if let Some(left) = self.inputs.get_mut(idx - 1) {
                    left.gain_right = Some(gain);
                }
            }
            self.device_input_gain.insert(idx, gain);
            return;
        }
        if let Some((idx, volume)) = Self::ucx_volume_from_state(addr, value) {
            log::debug!("UCX state {addr:#06x} = {value:#06x}: output {idx} volume {volume:.4}");
            if let Some(output) = self.outputs.get_mut(idx) {
                output.volume = volume;
            }
            self.device_output_volume.insert(idx, volume);
            return;
        }
        if addr as u8 == 1 {
            if let Some(idx) = ucx::output_index_from_state(addr & 0xff00) {
                let balance = (value as i16).clamp(-100, 100) as i8;
                if let Some(output) = self.outputs.get_mut(idx) {
                    output.balance = balance;
                }
                if self.output_linked(idx / 2) {
                    let left = idx & !1;
                    for i in [left, left + 1] {
                        if let Some(output) = self.outputs.get_mut(i) {
                            output.balance = balance;
                        }
                    }
                }
                return;
            }
        }
        match addr {
            0x3d00 => {
                // Live twin of the startup seed: the word names the
                // active monitor pair; it does not carry Speaker B
                // on/off or its assignment.
                if let Some(pair) = ucx::internal_pair_from_dsp_pair(value as usize) {
                    self.settings.main_out = Some(pair);
                }
            }
            ucx::global::DIM => self.settings.dim = value != 0,
            ucx::global::RECALL_LEVEL => {
                // The device holds the host recall level in this word.
                // An original-ARC long-press store shifts the firmware
                // store and emits the shifted recall level here
                // (0.1 dB, signed); adopt it so the model follows.
                self.settings.recall_db =
                    (value as i16 as f32 / 10.0).clamp(-65.0, 6.0);
            }
            ucx::global::MONITOR_FLAGS => {
                self.settings.mono = value & 0x02 != 0;
            }
            // Original ARC (SimpleARC) forwarded control state.
            0x3f03 => self.apply_simplearc_word(value),
            // Forwarded ARC USB key mask (802 generation >= 0x14 only).
            0x3f06 => self.apply_simplearc_pc_mask(value),
            _ => log::debug!("UCX state {addr:#06x} = {value:#06x}: no handler"),
        }
    }

    fn drain_events(&mut self) {
        // The queue can hold events accumulated while TotalControl was closed.
        // Drain it completely in bounded batches so a status event from the
        // front panel is not left behind a run of meter packets.
        for _batch in 0..64 {
            let mut events = Vec::new();
            {
                let t = self.transport();
                for _ in 0..256 {
                    match t.wait(Duration::ZERO) {
                        Ok(true) => match t.read_event() {
                            Ok(e) => events.push(e),
                            Err(_) => break,
                        },
                        _ => break,
                    }
                }
            }
            if events.is_empty() {
                break;
            }
            let full_batch = events.len() == 256;
            for event in events {
                match event.kind {
                    EV_METER => {
                        if self.is_uc() {
                            // The driver emits one complete heartbeat: the
                            // RMS half first, the peak half second.  Role is
                            // positional, never a word inside a page.
                            if event.flags & EV_FLAG_METER_PAIR != 0 {
                                // A pair whose order the driver could not
                                // resolve is still applied in arrival order,
                                // so the meters never stop; the flag records
                                // that the roles are unverified.
                                self.uc_meters.apply_heartbeat(&event.data);
                                self.uc_meter_phase_lost = event.flags & EV_FLAG_PHASE_LOST != 0;
                            } else if let Some(packet) = UcMeterPacket::parse(&event.data) {
                                // Variant without the heartbeat quirk: legacy
                                // single-page classification.
                                self.uc_meters.apply(&packet);
                            } else if let Some(rms) = UcRmsPacket::parse(&event.data) {
                                self.uc_meters.apply_rms(&rms);
                            }
                        } else if let Ok(p) = MeterPacket::parse(&event.data) {
                            self.meters.apply(&p);
                        }
                    }
                    EV_STATUS => self.uc_status_event(&event.data),
                    EV_STATE => {
                        // The IF1 state stream is mostly status words.  Decode
                        // the global monitor flags we know; do not guess at
                        // per-channel register meaning from a poll.
                        for w in event.data.chunks_exact(4) {
                            let raw = u32::from_le_bytes(w.try_into().unwrap());
                            let addr = ((raw >> 16) & 0x7fff) as u16;
                            let value = raw as u16;
                            self.apply_ucx_state_word(addr, value);
                        }
                    }
                    EV_LATCH => {
                        // A latch means the device silenced its outputs after
                        // an OUT underrun.  Leave the model untouched; expose
                        // it to the UI as muted hardware?  The kernel
                        // auto-recovers.
                    }
                    _ => {}
                }
            }
            if !full_batch {
                break;
            }
        }
    }

    /// Trim (T) gain factor: 1.0 at 0 dB, lower when the channel is
    /// attenuated.  Applied when a send is written, never stored in the
    /// model.
    fn trim_gain(&self, channel: ChannelId) -> f32 {
        let db = match channel {
            ChannelId::Input(i) => self.inputs.get(i).map(|c| c.trim).unwrap_or(0.0),
            ChannelId::Playback(i) => self.playbacks.get(i).map(|c| c.trim).unwrap_or(0.0),
            ChannelId::Output(_) => 0.0,
        };
        10f32.powf(db.clamp(-65.0, 0.0) / 20.0)
    }

    /// The trim factor for one send into `output`.  A No-Trim destination
    /// is excluded, so the send keeps its untrimmed level.
    fn dest_trim(&self, channel: ChannelId, output: usize) -> f32 {
        if self.outputs.get(output).is_some_and(|o| o.no_trim) {
            1.0
        } else {
            self.trim_gain(channel)
        }
    }

    /// The level a channel's send should have on the device after mute and
    /// the current solo set.  The model volume is never changed by solo.
    fn input_send_effective(&self, idx: usize, output: usize) -> f32 {
        let channel = ChannelId::Input(idx);
        let pair_soloed = self.soloed_at.iter().any(|(_, pair)| *pair == output);
        let solo_active = !self.soloed.is_empty() || pair_soloed;
        let allowed = self.soloed.contains(&channel) || self.soloed_at.contains(&(channel, output));
        if self.muted.contains(&channel) || (solo_active && !allowed) {
            0.0
        } else {
            self.inputs
                .get(idx)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .unwrap_or(0.0)
        }
    }

    fn playback_send_effective(&self, idx: usize, output: usize) -> f32 {
        let channel = ChannelId::Playback(idx);
        let pair_soloed = self.soloed_at.iter().any(|(_, pair)| *pair == output);
        let solo_active = !self.soloed.is_empty() || pair_soloed;
        let allowed = self.soloed.contains(&channel) || self.soloed_at.contains(&(channel, output));
        if self.muted.contains(&channel) || (solo_active && !allowed) {
            0.0
        } else {
            self.playbacks
                .get(idx)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .unwrap_or(0.0)
        }
    }

    /// Write one input send without changing the fader model.  The UC/UCX
    /// register writers read the channel volumes, so the two sides of a
    /// stereo input are staged together and restored afterwards.
    fn write_input_send(&mut self, idx: usize, output: usize) -> Result<(), Error> {
        if idx >= self.inputs.len() || output >= PAIRS {
            return Err(Error::InvalidChannel(format!("input {idx}/{output}")));
        }
        let base = idx & !1;
        let other = base ^ 1;
        if other >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx}/{output}")));
        }
        let saved_base = self.inputs[base].volumes[output];
        let saved_other = self.inputs[other].volumes[output];
        let eff_base = self.input_send_effective(base, output);
        let eff_other = self.input_send_effective(other, output);
        self.staged_record_volumes = Some((base, output, saved_base, saved_other));
        self.inputs[base].volumes[output] = eff_base;
        self.inputs[other].volumes[output] = eff_other;
        let level = self.input_send_effective(idx, output);
        let result = if self.is_uc() {
            self.uc_write_input(idx, output, level)
        } else {
            self.ucx_write_input(idx, output, level)
        };
        self.staged_record_volumes = None;
        self.inputs[base].volumes[output] = saved_base;
        self.inputs[other].volumes[output] = saved_other;
        result
    }

    /// Write one playback send without changing the fader model.  Pair
    /// writers (width/MS processing) read both channel volumes, so both are
    /// staged and restored.
    fn write_playback_send(&mut self, idx: usize, output: usize) -> Result<(), Error> {
        if idx >= self.playbacks.len() || output >= PAIRS {
            return Err(Error::InvalidChannel(format!("playback {idx}/{output}")));
        }
        let base = idx & !1;
        let other = base ^ 1;
        if other >= self.playbacks.len() {
            return Err(Error::InvalidChannel(format!("playback {idx}/{output}")));
        }
        let saved_base = self.playbacks[base].volumes[output];
        let saved_other = self.playbacks[other].volumes[output];
        let eff_base = self.playback_send_effective(base, output);
        let eff_other = self.playback_send_effective(other, output);
        self.playbacks[base].volumes[output] = eff_base;
        self.playbacks[other].volumes[output] = eff_other;
        let level = self.playback_send_effective(idx, output);
        let result = if self.is_uc() {
            self.uc_write_playback(idx, output, level)
        } else {
            self.ucx_write_playback(idx, output, level)
        };
        self.playbacks[base].volumes[output] = saved_base;
        self.playbacks[other].volumes[output] = saved_other;
        result
    }

    fn write_input_channel(&mut self, idx: usize) -> Result<(), Error> {
        for output in 0..PAIRS {
            self.write_input_send(idx, output)?;
        }
        Ok(())
    }

    fn write_playback_channel(&mut self, idx: usize) -> Result<(), Error> {
        for output in 0..PAIRS {
            self.write_playback_send(idx, output)?;
        }
        Ok(())
    }

    fn apply_input_volume(&mut self, idx: usize, output: usize, volume: f32) -> Result<(), Error> {
        if idx >= self.inputs.len() || output >= PAIRS {
            return Err(Error::InvalidChannel(format!("input {idx}/{output}")));
        }
        let volume = volume.clamp(0.0, 2.0);
        self.inputs[idx].volumes[output] = volume;
        self.clear_mono_input_cells(idx);
        self.clear_pair_overrides(ChannelId::Input(idx), output);
        if self.muted.contains(&ChannelId::Input(idx)) {
            if let Some((volumes, _)) = self.mute_saved.get_mut(&ChannelId::Input(idx)) {
                if let Some(slot) = volumes.get_mut(output) {
                    *slot = volume;
                }
            }
            return Ok(());
        }
        self.write_input_send(idx, output)
    }

    fn apply_playback_volume(
        &mut self,
        idx: usize,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        if idx >= self.playbacks.len() || output >= PAIRS {
            return Err(Error::InvalidChannel(format!("playback {idx}/{output}")));
        }
        let volume = volume.clamp(0.0, 2.0);
        self.playbacks[idx].volumes[output] = volume;
        self.clear_pair_overrides(ChannelId::Playback(idx), output);
        if self.muted.contains(&ChannelId::Playback(idx)) {
            if let Some((volumes, _)) = self.mute_saved.get_mut(&ChannelId::Playback(idx)) {
                if let Some(slot) = volumes.get_mut(output) {
                    *slot = volume;
                }
            }
            return Ok(());
        }
        self.write_playback_send(idx, output)
    }

    /// Speaker B link is a fader-group coupling: moving Main or Speaker B
    /// moves the other by the same dB delta, preserving their relative
    /// offset (RME manual 25.4: the faders "can be ganged via Link"). The
    /// coupling is host-side and identical on every model; only the volume
    /// write is device-specific. It is bidirectional and never copies an
    /// absolute level, so a Speaker B pair set below Main stays below Main.
    fn couple_speaker_b(&mut self, idx: usize, old: f32, new: f32) -> Result<(), Error> {
        if !self.speaker_b_linked
            || self.speaker_b_coupling_suppressed
            || self.output_fader_coupling_suppressed
        {
            return Ok(());
        }
        let (Some(main), Some(b)) = (self.settings.main_out, self.settings.main_b_out) else {
            return Ok(());
        };
        if main == b {
            return Ok(());
        }
        let peer_pair = if main == idx / 2 {
            b
        } else if b == idx / 2 {
            main
        } else {
            return Ok(());
        };
        let peer = peer_pair * 2 + idx % 2;
        if peer >= self.outputs.len() {
            return Ok(());
        }
        let peer_old = self.outputs[peer].volume;
        // A side at -inf has no dB delta; fall back to the moved level so a
        // fader coming off -inf still drives the peer.
        let peer_new = if old <= 0.0 || peer_old <= 0.0 {
            new
        } else {
            let delta = linear_db(new) - linear_db(old);
            db_to_linear(linear_db(peer_old) + delta).clamp(0.0, 2.0)
        };
        if self.outputs[peer].mute {
            return self.store_muted_output_fader(peer, peer_new);
        }
        if self.is_uc() {
            self.uc_write_output_volume(peer, peer_new)?;
            self.uc_write_output_master(peer, peer_new)?;
        } else {
            self.ucx_write_output_volume(peer, peer_new)?;
        }
        self.outputs[peer].volume = peer_new;
        Ok(())
    }

    /// An FX-return write on Main or Speaker B copies the absolute value
    /// to both sides of the partner pair, whether or not the Speaker B
    /// link is engaged. UCX-only (the UC has no FX return); the write is
    /// direct, so it does not re-enter `set_fx_return`. The suppression
    /// flags cover the non-panel paths (scene restore, within-pair link
    /// copies) that present an unequal pair as read back.
    fn couple_speaker_b_fx(&mut self, output: usize, new_db: f32) -> Result<(), Error> {
        if self.speaker_b_coupling_suppressed
            || self.output_fader_coupling_suppressed
            || self.is_uc()
        {
            return Ok(());
        }
        let (Some(main), Some(b)) = (self.settings.main_out, self.settings.main_b_out) else {
            return Ok(());
        };
        if main == b {
            return Ok(());
        }
        let peer_pair = if main == output / 2 {
            b
        } else if b == output / 2 {
            main
        } else {
            return Ok(());
        };
        let peer_db = new_db.clamp(-65.0, 0.0);
        for side in [peer_pair * 2, peer_pair * 2 + 1] {
            if side >= self.outputs.len() {
                continue;
            }
            self.ucx_write_fx_return(side, peer_db)?;
            self.outputs[side].fx_return_db = peer_db;
        }
        Ok(())
    }

    /// Write the preamp state that the UCX keeps in the unit but does not
    /// report at connect.  Without this the GUI can show a gain or 48 V
    /// state that the hardware does not have.
    ///
    /// Input gain is normally learned from the `0x8d` stream, but the unit
    /// only emits that word when the encoder moves; at startup the saved
    /// scene is the only value available.  The same applies to 48 V, Inst
    /// and Level, which have no state word at all.
    fn apply_ucx_preamp_state(&mut self) -> Result<(), Error> {
        let inputs = self.inputs.len().min(4);
        for idx in 0..inputs {
            if let Some(gain) = self.inputs[idx].gain {
                self.set_input_gain(idx, gain)?;
            }
            if let Some(gain_right) = self.inputs[idx].gain_right {
                // The right side stays independent even while the pair is
                // linked; `/2/gain` only moves the left side.
                self.set_input_gain_right(idx, gain_right)?;
            }
        }
        for idx in 0..inputs.min(2) {
            let phantom = self.inputs[idx].phantom;
            self.set_input_phantom(idx, phantom)?;
        }
        for idx in 2..inputs {
            let input = self.inputs[idx].clone();
            if input.has_instrument {
                self.set_input_instrument(idx, input.instrument)?;
            }
            if input.has_pad {
                self.set_input_pad(idx, input.pad)?;
            }
            if let Some(level) = input.level {
                self.set_input_level(idx, level)?;
            }
        }
        Ok(())
    }

    /// Write the UCX device group that has no host readback: the line and
    /// phones reference levels and the options word (clock source, optical
    /// format, SPDIF professional, word clock and EQ + D).
    fn apply_ucx_device_settings(&mut self) -> Result<(), Error> {
        self.set_line_out_ref(self.settings.line_out_ref)?;
        self.set_phones_ref(self.settings.phones_ref)?;
        self.set_line_in_ref_58(self.settings.line_in_ref_58)?;
        self.ucx_write_options()
    }

    /// Whether the assigned Main Out pair is muted.  TotalMix mirrors this
    /// in `0x3f9e` bit 2; the UCX keeps the output muted until that bit is
    /// cleared as well as the `NN02` mode bit.
    fn main_out_muted(&self) -> bool {
        let Some(pair) = self.settings.main_out else {
            return false;
        };
        self.outputs.get(pair * 2).is_some_and(|output| output.mute)
            || self
                .outputs
                .get(pair * 2 + 1)
                .is_some_and(|output| output.mute)
    }

    /// Current monitor flag word (`0x3f9e`): bit 0 Talkback, bit 1 Mono,
    /// bit 2 Main Out mute, bit 5 External Input.
    fn monitor_flags(&self) -> u16 {
        (self.talkback_active as u16)
            | ((self.settings.mono as u16) << 1)
            | ((self.main_out_muted() as u16) << 2)
            | ((self.settings.external_input as u16) << 5)
    }

    /// Write the monitor mask word (`0x3f98`) alone.
    fn write_monitor_mask(&mut self, mask: u16) -> Result<(), Error> {
        self.write_word(0x3f98, mask)
    }

    /// Write the current monitor flags word (`0x3f9e`) alone.
    fn write_monitor_flags(&mut self) -> Result<(), Error> {
        self.write_word(0x3f9e, self.monitor_flags())
    }

    /// Write flags then mask as one burst, the order the mono switch
    /// uses. Burst-assembly sites (talkback, external-input engage)
    /// keep building their own word lists because the flags word must
    /// land inside their atomic burst.
    fn write_monitor_words(&mut self, flags: u16, mask: u16) -> Result<(), Error> {
        self.write_words(&[(0x3f9e, flags), (0x3f98, mask)])
    }

    /// Write the model's normal sends back into one output pair.
    fn restore_pair_from_model(&mut self, pair: usize) -> Result<(), Error> {
        for idx in 0..self.inputs.len() {
            self.write_input_send(idx, pair)?;
        }
        for idx in 0..self.playbacks.len() {
            self.write_playback_send(idx, pair)?;
        }
        Ok(())
    }

    fn display_blocks_for_pair(&self, pair: usize) -> Option<(usize, usize)> {
        let display = self
            .profile
            .output_order()
            .iter()
            .position(|&p| p == pair)?;
        Some((display * 2, display * 2 + 1))
    }

    fn idle_monitor_mask(&self) -> u16 {
        if self.settings.mono {
            0x83ff
        } else {
            0xffff
        }
    }

    /// The zero-based DSP output channel of one cue source channel.
    ///
    /// The cue source is a mono output channel.  Its DSP channel is the
    /// pair's DSP base plus the side within the pair.
    fn cue_source_dsp(&self, channel: usize) -> Option<usize> {
        ucx::output_pair_dsp(channel / 2).map(|base| base + channel % 2)
    }

    fn cue_monitor_mask(&self, source: usize, target: usize) -> u16 {
        let dsp = self.cue_source_dsp(source).unwrap_or(0) as u16;
        let phones = self.settings.main_out != Some(target);
        0xfc40 | if phones { 0x80 } else { 0 } | dsp
    }

    /// Copy the cued output's submix into the Cue/PFL target.  The target
    /// is replaced, not mixed with the source.
    ///
    /// The source is one output channel.  A linked pair carries one stereo
    /// submix, so its left and right cells go to the target's left and right
    /// sides.  A split pair carries one mono submix on the selected side, so
    /// that side's cells feed both target sides.
    /// Execute an output link sequence's steps (UCX class). The UC
    /// branch of `set_output_linked` keeps its inline body.
    fn execute_output_link_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        pair: usize,
        linked: bool,
        pair_volume: f32,
        balance: i8,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::{Family, Step};
        let (left, right) = (pair * 2, pair * 2 + 1);
        for step in steps {
            match step {
                Step::WriteStereoWords { family: Family::Output } => {
                    self.ucx_write_output_stereo(left, linked)?;
                    self.ucx_write_output_stereo(right, linked)?;
                }
                Step::StoreLinkLeaf { family: Family::Output } => {
                    let v = &mut self.settings.output_link;
                    if v.len() <= pair {
                        v.resize(pair + 1, true);
                    }
                    v[pair] = linked;
                }
                Step::FoldPairSources { family: Family::Output } => {
                    self.fold_pair_sources(pair)?;
                }
                Step::CopyOutputPairControls => {
                    let saved_output = self.outputs.get(left).cloned();
                    let saved_mute = saved_output.as_ref().map(|o| o.mute);
                    // Loopback, Talkback receive and No Trim are pair
                    // controls in the linked view.  TotalMix copies the
                    // left side over the right when the pair is linked.
                    let loopback = self.outputs[left].loopback;
                    let talkback = self.outputs[left].talkback;
                    let no_trim = self.outputs[left].no_trim;
                    if self.outputs[right].loopback != loopback {
                        self.set_loopback(pair, loopback)?;
                    }
                    if self.outputs[right].talkback != talkback {
                        self.set_talkback_receive(right, talkback)?;
                    }
                    if self.outputs[right].no_trim != no_trim {
                        self.set_no_trim(right, no_trim)?;
                    }
                    if let Some(mute) = saved_mute {
                        self.set_mute(ChannelId::Output(right), mute)?;
                    }
                    if let Some(saved) = saved_output {
                        if let Some(eq) = saved.eq {
                            self.set_output_eq(right, &eq)?;
                        }
                        if let Some(dynamics) = saved.dynamics {
                            self.set_dynamics(ChannelId::Output(right), &dynamics)?;
                        }
                        // Copying the left side's FX return onto the right
                        // is a within-pair stereo link, not a
                        // Main/Speaker B move.
                        self.speaker_b_coupling_suppressed = true;
                        let _ = self.set_fx_return(right, saved.fx_return_db);
                        self.speaker_b_coupling_suppressed = false;
                    }
                }
                Step::SetOutputPairLevels => {
                    if !linked {
                        self.reset_pair_block_balances(pair);
                    }
                    self.set_volume(ChannelId::Output(left), 0, pair_volume)?;
                    self.set_volume(ChannelId::Output(right), 0, pair_volume)?;
                    self.set_pan(ChannelId::Output(left), 0, balance)?;
                    self.set_pan(ChannelId::Output(right), 0, balance)?;
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in an output link sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute an input link sequence's steps (UCX class). The UC
    /// branch of `set_input_pair_linked` keeps its inline body.
    fn execute_input_link_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        pair: usize,
        linked: bool,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::{Family, Step};
        let (left, right) = (pair * 2, pair * 2 + 1);
        for step in steps {
            match step {
                Step::WriteStereoWords { family: Family::Input } => {
                    self.ucx_write_input_stereo(left, linked)?;
                    self.ucx_write_input_stereo(right, linked)?;
                }
                Step::StoreLinkLeaf { family: Family::Input } => {
                    let v = &mut self.settings.input_pair_link;
                    if v.len() <= pair {
                        v.resize(pair + 1, true);
                    }
                    v[pair] = linked;
                }
                Step::CopyInputStripToPartner => {
                    if linked {
                        let saved = self.inputs.get(left).cloned();
                        if let Some(saved) = saved {
                            // Write the odd channel's device registers on
                            // the link transition.  The strip copy below
                            // then makes the model match the host on both
                            // link and split.
                            let _ = self.set_mute(ChannelId::Input(right), saved.mute);
                            let _ = self.set_solo(ChannelId::Input(right), saved.solo);
                            if saved.channel_type == ChannelType::Mic {
                                let _ = self.set_input_phantom(left, saved.phantom);
                            }
                            if saved.has_pad {
                                let _ = self.set_input_pad(left, saved.pad);
                            }
                            if saved.has_instrument {
                                let _ = self.set_input_instrument(left, saved.instrument);
                            }
                            if let Some(gain) = saved.gain {
                                let _ = self.set_input_gain(left, gain);
                            }
                            if let Some(level) = saved.level {
                                let _ = self.set_input_level(right, level);
                                let _ = self.set_input_level(left, level);
                            }
                            if left < 2 {
                                let _ = self.set_autoset(right, saved.autoset);
                                let _ = self.set_autoset(left, saved.autoset);
                            }
                            if let Some(eq) = saved.eq {
                                let _ = self.apply_input_eq(right, &eq);
                            }
                            if let Some(dynamics) = saved.dynamics {
                                let _ = self.set_dynamics(ChannelId::Input(right), &dynamics);
                            }
                            let _ =
                                self.set_channel_fx_send(ChannelId::Input(right), saved.fx_send_db);
                        }
                    }
                }
                Step::MirrorInputStrip => {
                    if linked {
                        // A re-link keeps the even channel's pair-shared
                        // strip and discards the odd channel's edits.  A
                        // split reveals each channel's own strip.
                        mirror_input_strip(self.inputs_mut(), pair);
                    }
                }
                Step::RefreshSourcePans { family: Family::Input } => {
                    self.refresh_source_pans(
                        ChannelId::Input(left),
                        ChannelId::Input(right),
                        linked,
                    );
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in an input link sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute a dim sequence's steps. Guards live in `set_dim_with`;
    /// the volume loops and the DIM word write move verbatim.
    fn execute_dim_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        amount_db: f32,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        for step in steps {
            match step {
                Step::CaptureDimVolumes => {
                    let pairs = self.control_room_dim_pairs();
                    let mut saved = Vec::with_capacity(pairs.len());
                    for pair in pairs {
                        let left = pair * 2;
                        let right = left + 1;
                        if right >= self.outputs.len() {
                            return Err(Error::InvalidChannel(format!(
                                "Speaker pair {pair}"
                            )));
                        }
                        saved.push((
                            pair,
                            self.outputs[left].volume,
                            self.outputs[right].volume,
                        ));
                    }
                    self.dim_saved = saved;
                    self.settings.dim_saved = self.dim_saved.clone();
                    self.dim_amount_db = amount_db.clamp(-65.0, 0.0);
                }
                Step::ScaleSavedVolumes => {
                    let amount = amount_db.clamp(-65.0, 0.0);
                    self.dim_amount_db = amount;
                    let dim = move |v: f32| {
                        if v <= 0.0 {
                            0.0
                        } else {
                            db_to_linear(linear_db(v) + amount)
                        }
                    };
                    let saved = self.dim_saved.clone();
                    for (pair, left_level, right_level) in saved {
                        self.set_volume(ChannelId::Output(pair * 2), 0, dim(left_level))?;
                        self.set_volume(
                            ChannelId::Output(pair * 2 + 1),
                            0,
                            dim(right_level),
                        )?;
                    }
                    self.settings.dim_saved = self.dim_saved.clone();
                }
                Step::RestoreSavedVolumes => {
                    let saved = std::mem::take(&mut self.dim_saved);
                    for (saved_pair, left_level, right_level) in saved {
                        self.set_volume(ChannelId::Output(saved_pair * 2), 0, left_level)?;
                        self.set_volume(
                            ChannelId::Output(saved_pair * 2 + 1),
                            0,
                            right_level,
                        )?;
                    }
                }
                Step::WriteDimWord(value) => {
                    if !self.is_uc() {
                        self.write_word(ucx::global::DIM, *value)?;
                    }
                }
                Step::MarkDimOn => {
                    self.settings.dim = true;
                }
                Step::ClearDimState => {
                    self.settings.dim = false;
                    self.settings.dim_saved.clear();
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in a dim sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute the recall sequence's steps. The Main step records the
    /// delta and branch for the Speaker B step.
    fn execute_recall_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        pair: usize,
        db: f32,
        level: f32,
        linked_b: Option<usize>,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        let (left, right) = (pair * 2, pair * 2 + 1);
        let mut delta_db = 0.0f32;
        let mut from_zero = false;
        let mut dim_branch = false;
        for step in steps {
            match step {
                Step::RecallMainPair => {
                    if self.settings.dim {
                        if let Some(entry) =
                            self.dim_saved.iter_mut().find(|(p, _, _)| *p == pair)
                        {
                            let main_pre = entry.1.max(entry.2);
                            delta_db = db - linear_db(main_pre);
                            from_zero = main_pre <= 0.0;
                            entry.1 = level;
                            entry.2 = level;
                            let dimmed =
                                db_to_linear(linear_db(level) + self.dim_amount_db);
                            self.set_volume(ChannelId::Output(left), 0, dimmed)?;
                            self.set_volume(ChannelId::Output(right), 0, dimmed)?;
                            dim_branch = true;
                        }
                    }
                    if !dim_branch {
                        let main_cur =
                            self.outputs[left].volume.max(self.outputs[right].volume);
                        delta_db = db - linear_db(main_cur);
                        from_zero = main_cur <= 0.0;
                        self.set_volume(ChannelId::Output(left), 0, level)?;
                        self.set_volume(ChannelId::Output(right), 0, level)?;
                    }
                }
                Step::RecallLinkedB => {
                    if let Some(b) = linked_b {
                        if dim_branch {
                            if let Some(bentry) =
                                self.dim_saved.iter_mut().find(|(p, _, _)| *p == b)
                            {
                                let shift = |src: f32| -> f32 {
                                    if from_zero || src <= 0.0 {
                                        level
                                    } else {
                                        db_to_linear(linear_db(src) + delta_db)
                                            .clamp(0.0, 2.0)
                                    }
                                };
                                bentry.1 = shift(bentry.1);
                                bentry.2 = shift(bentry.2);
                                let bl =
                                    db_to_linear(linear_db(bentry.1) + self.dim_amount_db);
                                let br =
                                    db_to_linear(linear_db(bentry.2) + self.dim_amount_db);
                                self.set_volume(ChannelId::Output(b * 2), 0, bl)?;
                                self.set_volume(ChannelId::Output(b * 2 + 1), 0, br)?;
                            }
                        } else {
                            for side in [b * 2, b * 2 + 1] {
                                let src = self.outputs[side].volume;
                                let target = if from_zero || src <= 0.0 {
                                    level
                                } else {
                                    db_to_linear(linear_db(src) + delta_db).clamp(0.0, 2.0)
                                };
                                self.set_volume(ChannelId::Output(side), 0, target)?;
                            }
                        }
                    }
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in the recall sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute a monitor assignment sequence's steps (UCX class).
    /// Conditional releases check the previous assignment in the
    /// wrapper, exactly as the inline bodies did.
    fn execute_assignment_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        pair: Option<usize>,
        previous: Option<usize>,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        for step in steps {
            match step {
                Step::ReleaseMutefxIfActive => {
                    if previous.is_some() && self.settings.mute_fx {
                        self.set_mute_fx(false)?;
                    }
                }
                Step::ReleaseExternalIfActive => {
                    if previous.is_some() && self.settings.external_input {
                        self.release_external_input()?;
                    }
                }
                Step::ReleaseSpeakerBIfActive => {
                    if previous.is_some() && self.settings.speaker_b {
                        self.set_speaker_b(false)?;
                    }
                }
                Step::ReleaseDimIfActive => {
                    if previous.is_some() && self.settings.dim {
                        self.set_dim(false)?;
                    }
                }
                Step::UnmuteOldMonitorPair => {
                    if previous.is_some() {
                        if let Some(old) = previous {
                            self.control_room_set_monitor_muted(old, false)?;
                        }
                    }
                }
                Step::StoreMainOutAssignment => {
                    self.settings.main_out = pair;
                }
                Step::StoreMainBAssignment => {
                    self.settings.main_b_out = pair;
                }
                Step::ClearSpeakerBIfNone => {
                    if pair.is_none() {
                        self.settings.speaker_b = false;
                    }
                }
                Step::WriteSpeakerBState => {
                    self.control_room_write_speaker_b_state(self.settings.speaker_b)?;
                }
                Step::WriteMonitorFlags => {
                    self.write_monitor_flags()?;
                }
                Step::ReconcileControlRoom => {
                    self.reconcile_control_room();
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in an assignment sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute a Mute FX sequence's steps (UCX class).
    fn execute_mutefx_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        pairs: &[usize],
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        for step in steps {
            match step {
                Step::CaptureAndMuteFxReturns => {
                    // Only the Main pair's FX returns are saved. Every
                    // monitor pair is muted, and the release writes the
                    // saved Main-left value to both sides of each other
                    // monitor pair.
                    let mut saved = Vec::with_capacity(2);
                    if let Some(&main) = pairs.first() {
                        for side in 0..2 {
                            let idx = main * 2 + side;
                            if let Some(output) = self.outputs.get(idx) {
                                saved.push((idx, output.fx_return_db));
                            }
                        }
                    }
                    self.mute_fx_saved = Some(saved);
                    for pair in pairs {
                        for side in 0..2 {
                            self.ucx_write_fx_return(pair * 2 + side, -65.0)?;
                        }
                    }
                    self.settings.mute_fx = true;
                }
                Step::RestoreFxReturns => {
                    let saved = self.mute_fx_saved.take().unwrap_or_else(|| {
                        pairs
                            .first()
                            .into_iter()
                            .flat_map(|pair| [pair * 2, pair * 2 + 1])
                            .filter_map(|idx| {
                                self.outputs.get(idx).map(|out| (idx, out.fx_return_db))
                            })
                            .collect()
                    });
                    let main_left = saved.first().map(|entry| entry.1);
                    for (idx, db) in &saved {
                        self.ucx_write_fx_return(*idx, *db)?;
                    }
                    if let Some(db) = main_left {
                        for pair in pairs.iter().skip(1) {
                            for side in 0..2 {
                                self.ucx_write_fx_return(pair * 2 + side, db)?;
                            }
                        }
                    }
                }
                Step::ClearMutefx => {
                    self.settings.mute_fx = false;
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in a mute-FX sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Execute the Speaker B switch sequence. Assignment guards and
    /// the already-in-state reconcile stay in `set_speaker_b`.
    fn execute_speaker_b_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        on: bool,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        // Mono belongs to both monitor pairs; it is released from the
        // old pair before switching and reapplied afterwards.
        let mut mono_active = false;
        for step in steps {
            match step {
                Step::ReleaseMonoIfActive => {
                    mono_active = self.settings.mono;
                    if mono_active {
                        self.set_mono(false)?;
                    }
                }
                Step::StoreSpeakerBFlag => {
                    self.settings.speaker_b = on;
                }
                Step::ReconcileControlRoom => {
                    self.reconcile_control_room();
                }
                Step::WriteSpeakerBState => {
                    self.control_room_write_speaker_b_state(on)?;
                }
                Step::ReapplyMonoIfActive => {
                    if mono_active {
                        self.set_mono(true)?;
                    }
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in the speaker-B sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    fn apply_cue(&mut self, source: usize, target: usize) -> Result<(), Error> {
        let source_pair = source / 2;
        let source_side = source % 2;
        let linked = self.output_linked(source_pair);
        let (source_left, source_right) = self
            .display_blocks_for_pair(source_pair)
            .ok_or_else(|| Error::InvalidChannel(format!("cue source {source}")))?;
        let (target_left, target_right) = self
            .display_blocks_for_pair(target)
            .ok_or_else(|| Error::InvalidChannel(format!("cue target {target}")))?;
        let target_dsp = ucx::output_pair_dsp(target)
            .ok_or_else(|| Error::InvalidChannel(format!("cue target {target}")))?;
        let source_block = if source_side == 0 {
            source_left
        } else {
            source_right
        };

        for source_idx in 0..self.inputs.len() + self.playbacks.len() {
            let Some(channel) = Self::matrix_source_channel(source_idx) else {
                continue;
            };
            let source = match channel {
                ChannelId::Input(i) => Source::Input(i),
                ChannelId::Playback(p) => Source::Playback(p),
                ChannelId::Output(_) => continue,
            };
            let (left_cell, right_cell) = if linked {
                (
                    self.cell_gain(channel, source_left).unwrap_or(0.0),
                    self.cell_gain(channel, source_right).unwrap_or(0.0),
                )
            } else {
                let gain = self.cell_gain(channel, source_block).unwrap_or(0.0);
                (gain, gain)
            };
            let left = left_cell * self.dest_trim(channel, target * 2);
            let right = right_cell * self.dest_trim(channel, target * 2 + 1);
            self.ucx_write_matrix(target_left as u8, source, left as f64)?;
            self.ucx_write_matrix(target_right as u8, source, right as f64)?;
        }

        for (idx, input) in self.inputs.iter().enumerate() {
            // The input fader record is stored per output pair, so a split
            // side uses its pair's record.  The matrix copy above carries the
            // side-specific gain.
            let volume = input.volumes.get(source_pair).copied().unwrap_or(0.0);
            let pan = input.pans.get(source_pair).copied().unwrap_or(0);
            let level = ucx::linear_to_tenths(volume) as i16;
            let pan_word = ucx::fader_pan(pan as i16);
            for side in 0..2 {
                let table = ucx::fader_table_reg((target_dsp + side) as u8, idx);
                self.write_fader_record(table, ucx::fader_level(level), pan_word)?;
            }
        }
        Ok(())
    }

    fn release_cue(&mut self) -> Result<(), Error> {
        if self.is_uc() {
            return self.uc_release_cue();
        }
        let Some((_, target, fx)) = self.cue_state.take() else {
            return Ok(());
        };
        self.execute_cue_steps(&totalcontrol_protocol::UCXUFX_CUE_OFF.steps, 0, target, &fx)
    }

    /// Execute a cue sequence's steps (UCX class). Guards live in
    /// `set_cue`/`release_cue`; this runs the engage/release steps.
    /// `fx` carries the release path's captured FX return levels.
    fn execute_cue_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        channel: usize,
        target: usize,
        fx: &[(usize, f32)],
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        let pair = channel / 2;
        for step in steps {
            match step {
                Step::CaptureFxMuteTarget => {
                    let mut captured = Vec::new();
                    for side in 0..2 {
                        let out = target * 2 + side;
                        if let Some(output) = self.outputs.get(out) {
                            captured.push((out, output.fx_return_db));
                        }
                    }
                    for (out, _) in &captured {
                        self.ucx_write_fx_return(*out, -65.0)?;
                    }
                    self.cue_state = Some((channel, target, captured));
                }
                Step::ApplyCueCopy => self.apply_cue(channel, target)?,
                Step::MarkCuedOutputs => {
                    for output in &mut self.outputs {
                        output.cue = false;
                    }
                    if self.output_linked(pair) {
                        // A linked pair is one output.  The strip is on its base
                        // channel and both DSP sides are cued.
                        for side in 0..2 {
                            if let Some(output) = self.outputs.get_mut(pair * 2 + side) {
                                output.cue = true;
                            }
                        }
                    } else if let Some(output) = self.outputs.get_mut(channel) {
                        output.cue = true;
                    }
                }
                Step::WriteCueMask => {
                    self.write_monitor_mask(self.cue_monitor_mask(channel, target))?
                }
                Step::RestorePairFromModel => self.restore_pair_from_model(target)?,
                Step::RestoreFxReturns => {
                    for (idx, db) in fx {
                        self.ucx_write_fx_return(*idx, *db)?;
                    }
                }
                Step::ClearCueFlags => {
                    for output in &mut self.outputs {
                        output.cue = false;
                    }
                }
                Step::WriteIdleMask => {
                    self.write_monitor_mask(self.idle_monitor_mask())?
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in a cue sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    fn release_external_input(&mut self) -> Result<(), Error> {
        if self.is_uc() {
            if let Some(saved) = self.uc_monitor_saved.take() {
                self.uc_monitor_restore(&saved)?;
            }
            self.settings.external_input = false;
            return Ok(());
        }
        let Some((pairs, fx)) = self.external_input_saved.take() else {
            self.settings.external_input = false;
            return Ok(());
        };
        self.execute_external_steps(
            &totalcontrol_protocol::UCXUFX_EXTERNAL_OFF.steps,
            0,
            0.0,
            &pairs,
            &fx,
        )
    }

    /// Execute an External Input sequence's steps (UCX class). Guards
    /// and the write batch live in `set_external_input_inner`; this
    /// runs the engage assembly or the release steps.
    fn execute_external_steps(
        &mut self,
        steps: &[totalcontrol_protocol::Step],
        source_pair: usize,
        gain_db: f32,
        pairs: &[usize],
        fx: &[(usize, f32)],
    ) -> Result<(), Error> {
        use totalcontrol_protocol::Step;
        let mut writes: Vec<(u16, u16)> = Vec::new();
        let mut fx_saved: Vec<(usize, f32)> = Vec::new();
        let mut fx_mute_idxs: Vec<usize> = Vec::new();
        for step in steps {
            match step {
                Step::ReplaceMonitorMixes => {
                    let gain = 10f32.powf(gain_db.clamp(-65.0, 0.0) / 20.0).clamp(0.0, 1.0);
                    let left = source_pair * 2;
                    let right = left + 1;
                    for pair in pairs {
                        let dsp = ucx::output_pair_dsp(*pair).ok_or_else(|| {
                            Error::InvalidChannel(format!("output pair {pair}"))
                        })?;
                        let sources = self.inputs.len() + self.playbacks.len();
                        for source in 0..sources {
                            let Some(channel) = Self::matrix_source_channel(source) else {
                                continue;
                            };
                            let source = match channel {
                                ChannelId::Input(i) => Source::Input(i),
                                ChannelId::Playback(p) => Source::Playback(p),
                                ChannelId::Output(_) => continue,
                            };
                            for block in [dsp, dsp + 1] {
                                writes.push((ucx::matrix_reg(block as u8, source), 0));
                            }
                        }
                        writes.push((
                            ucx::matrix_reg(dsp as u8, Source::Input(left)),
                            ucx::matrix_gain(gain as f64),
                        ));
                        writes.push((
                            ucx::matrix_reg((dsp + 1) as u8, Source::Input(right)),
                            ucx::matrix_gain(gain as f64),
                        ));
                        // Only the Main pair's FX returns are saved for
                        // the release; every monitor pair is muted.
                        for side in 0..2 {
                            let idx = pair * 2 + side;
                            if let Some(out) = self.outputs.get(idx) {
                                fx_mute_idxs.push(idx);
                                if pairs.first() == Some(pair) {
                                    fx_saved.push((idx, out.fx_return_db));
                                }
                            }
                        }
                    }
                }
                Step::MuteFxReturnWrites => {
                    let mute_src: Vec<usize> = if fx_mute_idxs.is_empty() {
                        fx_saved.iter().map(|entry| entry.0).collect()
                    } else {
                        fx_mute_idxs.clone()
                    };
                    for idx in &mute_src {
                        let idx = *idx;
                        let dsp = ucx::output_pair_dsp(idx / 2).ok_or_else(|| {
                            Error::InvalidChannel(format!("output {idx}"))
                        })?;
                        writes.push((
                            ucx::channel_reg(
                                ucx::output_channel(dsp + idx % 2),
                                ucx::offset::FX_RETURN,
                            ),
                            0xfd76,
                        ));
                    }
                }
                Step::SubmitExternalBurst => {
                    self.settings.external_input = true;
                    writes.push((0x3f9e, self.monitor_flags()));
                    self.write_words(&writes)?;
                    self.external_input_saved = Some((pairs.to_vec(), fx_saved.clone()));
                }
                Step::RestoreMonitorPairs => {
                    for pair in pairs {
                        self.restore_pair_from_model(*pair)?;
                    }
                }
                Step::RestoreFxReturns => {
                    for (idx, db) in fx {
                        self.ucx_write_fx_return(*idx, *db)?;
                    }
                    // The saved FX returns hold the Main pair only; the
                    // saved Main-left value goes to both sides of each
                    // other monitor pair.
                    if let Some((_, main_left)) = fx.first() {
                        for pair in pairs.iter().skip(1) {
                            for side in 0..2 {
                                self.ucx_write_fx_return(pair * 2 + side, *main_left)?;
                            }
                        }
                    }
                }
                Step::ReleaseExternalFlags => {
                    self.settings.external_input = false;
                    self.write_monitor_flags()?;
                }
                other => {
                    return Err(Error::InvalidChannel(format!(
                        "step {other:?} is not in an external-input sequence"
                    )))
                }
            }
        }
        Ok(())
    }

    /// Rewrite the cue target so it contains only the active PFL inputs at
    /// unity; all other sources are silent.
    fn rewrite_pfl_target(&mut self) -> Result<(), Error> {
        // UCX-only register traffic; see save_pfl_target.
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "PFL listening is not implemented for Fireface UC".into(),
            ));
        }
        let Some((target, _)) = self.pfl_saved else {
            return Ok(());
        };
        let dsp = ucx::output_pair_dsp(target)
            .ok_or_else(|| Error::InvalidChannel(format!("cue target {target}")))?;
        let sources = self.inputs.len() + self.playbacks.len();
        let mut writes = Vec::new();
        for source in 0..sources {
            let Some(channel) = Self::matrix_source_channel(source) else {
                continue;
            };
            let source = match channel {
                ChannelId::Input(i) => Source::Input(i),
                ChannelId::Playback(p) => Source::Playback(p),
                ChannelId::Output(_) => continue,
            };
            for block in [dsp, dsp + 1] {
                writes.push((ucx::matrix_reg(block as u8, source), 0));
            }
        }
        for channel in &self.pfl_active {
            let (idx, family) = match *channel {
                ChannelId::Input(idx) => (idx, 0u8),
                ChannelId::Playback(idx) => (idx, 1u8),
                ChannelId::Output(_) => continue,
            };
            if family == 0 && idx < 4 {
                for block in [dsp, dsp + 1] {
                    writes.push((
                        ucx::matrix_reg(block as u8, Source::Input(idx)),
                        ucx::matrix_gain(1.0),
                    ));
                }
            } else {
                let base = idx & !1;
                let count = if family == 0 {
                    self.inputs.len()
                } else {
                    self.playbacks.len()
                };
                if base + 1 < count {
                    let source = if family == 0 {
                        Source::Input(base)
                    } else {
                        Source::Playback(base)
                    };
                    let odd = if family == 0 {
                        Source::Input(base + 1)
                    } else {
                        Source::Playback(base + 1)
                    };
                    writes.push((
                        ucx::matrix_reg(dsp as u8, source),
                        ucx::matrix_gain(1.0),
                    ));
                    writes.push((
                        ucx::matrix_reg((dsp + 1) as u8, odd),
                        ucx::matrix_gain(1.0),
                    ));
                }
            }
        }
        self.write_words(&writes)
    }

    fn release_pfl(&mut self) -> Result<(), Error> {
        if let Some(saved) = self.pfl_saved.take() {
            self.restore_pfl_target(saved)?;
        }
        for channel in std::mem::take(&mut self.pfl_active) {
            self.set_pfl_state(channel, false);
        }
        Ok(())
    }
}

impl Fireface {
    /// Write one PFL leaf without touching the cue target.
    fn set_pfl_state(&mut self, channel: ChannelId, on: bool) {
        match channel {
            ChannelId::Input(idx) => {
                if let Some(input) = self.inputs.get_mut(idx) {
                    input.pfl = on;
                }
            }
            ChannelId::Playback(idx) => {
                if let Some(playback) = self.playbacks.get_mut(idx) {
                    playback.pfl = on;
                }
            }
            ChannelId::Output(_) => {}
        }
        if on {
            self.pfl_active.insert(channel);
        } else {
            self.pfl_active.remove(&channel);
        }
    }

    /// Save the target pair and its FX returns while PFL is listening.
    fn save_pfl_target(&mut self) -> Result<(), Error> {
        // The PFL target rewrite below is UCX register traffic.  The UC
        // PFL routing law is not mapped yet; refuse instead of writing
        // UCX words into a UC.
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "PFL listening is not implemented for Fireface UC".into(),
            ));
        }
        let target = self
            .pfl_target
            .ok_or_else(|| Error::InvalidChannel("PFL needs a Cue/PFL target".into()))?;
        let mut fx_saved = Vec::new();
        for side in 0..2 {
            let out = target * 2 + side;
            if let Some(output) = self.outputs.get(out) {
                fx_saved.push((out, output.fx_return_db));
            }
        }
        for (out, _) in &fx_saved {
            self.ucx_write_fx_return(*out, -65.0)?;
        }
        self.pfl_saved = Some((target, fx_saved));
        Ok(())
    }

    /// Restore the target pair and its FX returns without clearing PFL state.
    fn restore_pfl_target(&mut self, saved: (usize, Vec<(usize, f32)>)) -> Result<(), Error> {
        let (target, fx) = saved;
        self.restore_pair_from_model(target)?;
        for (idx, db) in fx {
            self.ucx_write_fx_return(idx, db)?;
        }
        Ok(())
    }

    /// Track whether a crosspoint write leaves an active send.  A cell at
    /// or below zero gain is not a send; every other write is.
    fn record_routing(&mut self, source: usize, pair: usize, gain: f32) {
        if gain > 0.0 {
            self.routed_pairs.insert((source, pair));
        } else {
            self.routed_pairs.remove(&(source, pair));
        }
    }

    /// Output pairs on the active monitor path: the Main Out pair and, when
    /// assigned, the Speaker B pair.  Mute FX and External Input apply to
    /// both so the action stays in effect when Main and Speaker B switch.
    fn control_room_monitor_pairs(&self) -> Vec<usize> {
        let mut pairs = Vec::new();
        if let Some(main) = self.settings.main_out {
            pairs.push(main);
        }
        if let Some(b) = self.settings.main_b_out {
            if !pairs.contains(&b) {
                pairs.push(b);
            }
        }
        pairs
    }
}

impl Fireface {
    /// Rewrite one input pair's routing through the device-specific writer.
    fn write_input_pair(&mut self, base: usize, pair: usize) -> Result<(), Error> {
        if self.is_uc() {
            self.uc_write_input_pair(base, pair)
        } else {
            self.ucx_write_input_pair(base, pair)
        }
    }

    /// Rewrite one playback pair's routing through the device-specific
    /// writer.
    fn write_playback_pair(&mut self, base: usize, pair: usize) -> Result<(), Error> {
        if self.is_uc() {
            self.uc_write_playback_pair(base, pair)
        } else {
            self.ucx_write_playback_pair(base, pair)
        }
    }

    /// Internal output pair and side of one physical matrix block.
    fn output_pair_side_for_block(&self, block: usize) -> Option<(usize, usize)> {
        for pair in 0..self.outputs.len() / 2 {
            let [left, right] = if self.is_uc() {
                [pair * 2, pair * 2 + 1]
            } else {
                let dsp = ucx::output_pair_dsp(pair)?;
                [dsp, dsp + 1]
            };
            if block == left {
                return Some((pair, 0));
            }
            if block == right {
                return Some((pair, 1));
            }
        }
        None
    }

    /// Rewrite one cell's effective coefficient after its mute override
    /// changed.  The matrix writers apply the override themselves, so this
    /// only supplies the stored gain (including width/M-S processing).
    fn rewrite_cell_after_mute(
        &mut self,
        channel: ChannelId,
        block: usize,
    ) -> Result<(), Error> {
        let Some((pair, side)) = self.output_pair_side_for_block(block) else {
            return Ok(());
        };
        match channel {
            ChannelId::Input(idx) => {
                let base = idx & !1;
                let width_active = self
                    .inputs
                    .get(base)
                    .is_some_and(|channel| channel.width != 1.0 || channel.ms_proc)
                    || self
                        .inputs
                        .get(idx)
                        .is_some_and(|channel| channel.width != 1.0 || channel.ms_proc);
                if width_active {
                    if self.is_uc() {
                        self.uc_write_input_pair(base, pair)
                    } else {
                        self.ucx_write_input_pair(base, pair)
                    }
                } else if self.is_uc() {
                    let gain = self.cell_gain(channel, block).unwrap_or(0.0)
                        * self.trim_gain(channel);
                    self.uc_write_matrix(block, idx, gain)
                } else {
                    let source = Source::Input(idx);
                    let gain = if let Some(stored) = self.matrix_overrides.get(&(idx, block)) {
                        *stored * self.trim_gain(channel)
                    } else {
                        self.cell_gain(channel, block).unwrap_or(0.0)
                            * self.dest_trim(channel, pair * 2 + side)
                    };
                    self.ucx_write_matrix(block as u8, source, gain as f64)
                }
            }
            ChannelId::Playback(idx) => {
                let base = idx & !1;
                let width_active = self
                    .playbacks
                    .get(base)
                    .is_some_and(|channel| channel.width != 1.0 || channel.ms_proc)
                    || self
                        .playbacks
                        .get(idx)
                        .is_some_and(|channel| channel.width != 1.0 || channel.ms_proc);
                if width_active {
                    if self.is_uc() {
                        self.uc_write_playback_pair(base, pair)
                    } else {
                        self.ucx_write_playback_pair(base, pair)
                    }
                } else if self.is_uc() {
                    let gain = self.cell_gain(channel, block).unwrap_or(0.0)
                        * self.trim_gain(channel)
                        * self.playback_phase_sign(idx);
                    let source = 18 + idx;
                    self.uc_write_matrix(block, source, gain)
                } else {
                    let dev = self.playbacks[idx].id;
                    let source_index = Self::matrix_source_index(channel).unwrap_or(idx);
                    let gain = if let Some(stored) =
                        self.matrix_overrides.get(&(source_index, block))
                    {
                        *stored * self.trim_gain(channel)
                    } else {
                        self.cell_gain(channel, block).unwrap_or(0.0)
                            * self.dest_trim(channel, pair * 2 + side)
                            * self.playback_phase_sign(idx)
                    };
                    self.ucx_write_matrix(block as u8, Source::Playback(dev), gain as f64)
                }
            }
            ChannelId::Output(_) => Ok(()),
        }
    }

    /// Store a muted output's fader level. On the UC the output fader word
    /// is the mute mechanism (mute writes zero), so the level is held for
    /// unmute and no device word moves. On every other model the output
    /// mute is a separate bit (`NN02`) and the fader word (`NN00`) is
    /// independent: it carries the stored level even while muted, so a
    /// scene restore or a fader move leaves the unit's fader at the stored
    /// value and the startup comparison agrees. The held value always
    /// tracks the model, so unmute restores the latest level.
    fn store_muted_output_fader(&mut self, idx: usize, v: f32) -> Result<(), Error> {
        self.outputs[idx].volume = v;
        self.output_mute_saved.insert(idx, v);
        if !self.is_uc() {
            self.ucx_write_output_volume(idx, v)?;
        }
        Ok(())
    }

}

/// Whether a captured state dump is complete enough to compare
/// and seed from, under one protocol class's named dump words. One
/// criterion for every startup consumer; the words come from the
/// profile class store (`WordDumpSpec`), never from literals here.
///
/// Heuristic, not a protocol law: on the verified class a complete
/// dump carries over the stated minimum word count and includes the
/// class completion sentinel. The exact terminal rule is an open
/// item (E12); until it is decoded, a dump failing this test is
/// treated as absent rather than partially trusted.
pub fn dump_is_complete(
    words: &std::collections::HashMap<u16, u16>,
    spec: &crate::profile::WordDumpSpec,
) -> bool {
    words.len() >= spec.minimum_words && words.contains_key(&spec.completion_sentinel)
}

impl RmeDevice for Fireface {
    fn flush_control_writes(&self) -> Result<(), Error> {
        match &self.async_writer {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }

    fn model_name(&self) -> &str {
        self.model.name()
    }

    fn serial_number(&self) -> Option<&str> {
        Some(self.serial())
    }

    fn firmware_version(&self) -> Option<u32> {
        Some(self.firmware())
    }

    fn hardware_revision(&self) -> Option<u32> {
        self.hardware_revision()
    }

    fn reverb_generation_key(&self) -> crate::device::GenerationKey {
        self.reverb_product_and_version()
    }

    fn profile_id(&self) -> Option<crate::profile::ProfileId> {
        Some(self.profile.id)
    }

    fn arc_generation(&self) -> u8 {
        self.state_words
            .get(&0x3f00)
            .map(|word| (word >> 8) as u8)
            .unwrap_or(0xff)
    }

    fn set_program_keys(&mut self, config: &crate::program_keys::ProgramKeysConfig) {
        self.program_keys.apply_config(config);
    }

    fn apply_host_key(&mut self, row: usize) {
        let mut keys = std::mem::take(&mut self.program_keys);
        keys.apply_host_key(self, row);
        self.program_keys = keys;
    }

    fn card_id(&self) -> Option<String> {
        Some(self.card_id())
    }

    fn personality_label(&self) -> Option<&'static str> {
        Some(self.personality().short_label())
    }

    fn device_rate(&self) -> Option<u32> {
        Fireface::device_rate(self)
    }

    fn transport_diagnostics(
        &self,
    ) -> Option<crate::fireface::abi::HwdepDiagnostics> {
        Fireface::transport_counters(self)
    }

    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        Fireface::set_word_clock_termination(self, on)
    }

    fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        Fireface::set_standalone_midi(self, on)
    }

    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        Fireface::set_word_clock_single_speed(self, on)
    }

    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        Fireface::set_spdif_professional(self, on)
    }

    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        Fireface::set_line_in_ref(self, code)
    }

    fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        Fireface::set_line_in_ref_58(self, code)
    }

    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        Fireface::set_line_out_ref(self, code)
    }

    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        Fireface::set_phones_ref(self, code)
    }

    fn input_sync_status(&self) -> Vec<crate::device::InputSyncState> {
        Fireface::input_sync_status(self)
    }

    fn canonical_model(&self) -> &str {
        self.model.name()
    }

    fn capabilities(&self) -> crate::capabilities::DeviceCapabilities {
        let mut caps = self.profile.capabilities();
        // The UC had two main-board revisions. The earlier (Hw Rev 3,
        // firmware 127) sets word-clock termination with a rear mechanical
        // switch; options bit 0 is inert there (verified on a unit). The
        // later (Hw Rev 6, firmware 138, UCX board) implements it in
        // software. Firmware 128-137 is unmeasured; treat it as the earlier
        // revision so no inert control is shown. See
        // docs/work/UC/FIREFACE-UC-WIN-RME.md and UC-OPEN-WORK.md.
        if self.model == Model::Uc && self.firmware() < 138 {
            caps.word_clock_termination = false;
        }
        caps
    }

    fn protocol_features(&self) -> bool {
        self.profile.capabilities().protocol_features
    }

    fn loopback_supported(&self) -> bool {
        self.profile.capabilities().loopback
    }

    fn phase_supported(&self) -> bool {
        self.profile.capabilities().phase
    }

    fn output_balance_supported(&self) -> bool {
        self.profile.capabilities().output_balance
    }

    fn stereo_split_supported(&self) -> bool {
        self.profile.capabilities().stereo_split
    }

    fn class_compliant(&self) -> bool {
        self.profile.capabilities().class_compliant
    }

    fn is_connected(&self) -> bool {
        self.transport().is_connected()
    }

    fn output_pair_count(&self) -> usize {
        PAIRS
    }

    fn main_display_pairs(&self) -> usize {
        // Rate-banded presence row (UCX 9/7/6 by band), from the profile.
        self.profile
            .main_display_pairs_at(self.settings.sample_rate)
    }

    fn output_display_order(&self) -> Vec<usize> {
        self.profile.output_order().to_vec()
    }

    fn factory_main_out_channel(&self) -> f32 {
        match self.model {
            Model::Ucx => 6.0,
            Model::Uc => 6.0,
        }
    }

    fn decoded_connect_dump(&self) -> Option<super::dump::DecodedDump> {
        self.startup_dump_decoded.clone()
    }

    fn dump_output_volumes(&self) -> Vec<(usize, f32)> {
        // A complete dump (sentinel word present) that omits an
        // output's fader word carries that output at the dump
        // default: silence.  Reporting only the present words
        // would leave absent outputs at whatever the persisted
        // state seeded them with (0 dB), so fill the gaps.
        if !self.dump_words_complete(&self.pre_connect_words) {
            return Vec::new();
        }
        let present: std::collections::HashMap<usize, f32> = self
            .readable_state()
            .map(|state| state.output_volume.into_iter().collect())
            .unwrap_or_default();
        (0..self.outputs.len())
            .map(|idx| (idx, present.get(&idx).copied().unwrap_or(0.0)))
            .collect()
    }

    fn dump_input_gains(&self) -> Vec<(usize, u32)> {
        if !self.dump_words_complete(&self.pre_connect_words) {
            return Vec::new();
        }
        self.readable_state()
            .map(|state| state.input_gain)
            .unwrap_or_default()
    }

    fn block5_tables(&self) -> &'static [crate::presets::Block5Table] {
        self.profile.block5
    }

    fn matrix_uses_display_order(&self) -> bool {
        self.is_uc()
    }

    fn open() -> Result<Self, Error>
    where
        Self: Sized,
    {
        Fireface::open()
    }

    fn inputs(&self) -> &[InputChannel] {
        &self.inputs
    }

    fn inputs_mut(&mut self) -> &mut [InputChannel] {
        &mut self.inputs
    }

    fn playbacks(&self) -> &[PlaybackChannel] {
        &self.playbacks
    }

    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] {
        &mut self.playbacks
    }

    fn outputs(&self) -> &[OutputChannel] {
        &self.outputs
    }

    fn outputs_mut(&mut self) -> &mut [OutputChannel] {
        &mut self.outputs
    }

    fn settings(&self) -> &DeviceSettings {
        &self.settings
    }

    fn settings_mut(&mut self) -> &mut DeviceSettings {
        &mut self.settings
    }

    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        let (left, right) = (pair * 2, pair * 2 + 1);
        if left >= self.outputs.len() || right >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output pair {pair}")));
        }
        if !self.output_linked(pair) {
            return self.set_volume(
                ChannelId::Output(if which == 0 { left } else { right }),
                0,
                volume,
            );
        }
        if !self.is_uc() {
            self.set_volume(ChannelId::Output(left), 0, volume)?;
            return self.set_volume(ChannelId::Output(right), 0, volume);
        }
        // The UC output fader is a pair level; balance is the difference in
        // the two channel volumes.  Move both by the same dB offset so a
        // fader drag cannot flatten an existing balance, and rebuild the
        // pair from the stored balance after a silent stretch.
        let (new_left, new_right) = linked_output_volumes(
            volume,
            self.outputs[left].volume,
            self.outputs[right].volume,
            self.outputs[left].balance,
        );
        self.set_volume(ChannelId::Output(left), 0, new_left)?;
        self.set_volume(ChannelId::Output(right), 0, new_right)
    }

    fn write_full_mixer(&mut self) -> Result<(), Error> {
        if !self.is_uc() {
            return Ok(());
        }
        let batch = self.begin_write_batch();
        let result = self.apply_uc_full_matrix();
        finish_live_batch(batch, result)
    }

    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error> {
        let batch = self.begin_write_batch();
        // Every fader runs to +6 dB, like TotalMix.
        let v = volume.clamp(0.0, 2.0);
        match channel {
            ChannelId::Output(idx) => {
                if idx >= BLOCKS {
                    return Err(Error::InvalidChannel(format!("output {idx}")));
                }
                let old = self.outputs[idx].volume;
                if self.outputs[idx].mute {
                    self.store_muted_output_fader(idx, v)?;
                    self.couple_speaker_b(idx, old, v)?;
                    return Ok(());
                }
                if self.is_uc() {
                    self.uc_write_output_volume(idx, v)?;
                    self.uc_write_output_master(idx, v)?;
                } else {
                    self.ucx_write_output_volume(idx, v)?;
                }
                self.outputs[idx].volume = v;
                // A UC linked pair stores balance as the ratio of its two
                // channel volumes.  Keep the derived balance so a later
                // move out of silence can rebuild both sides.
                if self.is_uc() && self.output_linked(idx / 2) {
                    let left = idx & !1;
                    let right = left | 1;
                    // Only a pair with both sides audible carries a
                    // balance.  A zero crossing must not overwrite the
                    // stored value with an extreme ratio.
                    if right < self.outputs.len()
                        && self.outputs[left].volume > 0.0
                        && self.outputs[right].volume > 0.0
                    {
                        let balance = output_balance_from_volumes(
                            self.outputs[left].volume,
                            self.outputs[right].volume,
                        );
                        self.outputs[left].balance = balance;
                        self.outputs[right].balance = balance;
                    }
                }
                self.couple_speaker_b(idx, old, v)?;
            }
            ChannelId::Input(idx) => self.apply_input_volume(idx, output, v)?,
            ChannelId::Playback(idx) => self.apply_playback_volume(idx, output, v)?,
        }
        finish_live_batch(batch, Ok(()))
    }

    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> {
        match channel {
            ChannelId::Output(idx) => self
                .outputs
                .get(idx)
                .map(|o| o.volume)
                .ok_or_else(|| Error::InvalidChannel(format!("output {idx}"))),
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .ok_or_else(|| Error::InvalidChannel(format!("input {idx}/{output}"))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .ok_or_else(|| Error::InvalidChannel(format!("playback {idx}/{output}"))),
        }
    }

    fn matrix_cells_supported(&self) -> bool {
        true
    }

    fn begin_metering(&mut self) {
        // Both models receive their meters from the device; there is no
        // host-side capture tap to start.
    }

    fn matrix_cell_routed(&self, channel: ChannelId, pair: usize) -> bool {
        if Self::matrix_source_index(channel).is_none() {
            return false;
        }
        // A routing exists while it has a level (GUI spec 8.1.1).  Both
        // sides of the pair contribute, so a split pair is routed when
        // either channel carries a send.
        self.matrix_blocks_for_pair(pair).iter().any(|block| {
            self.cell_gain(channel, *block)
                .is_some_and(|gain| gain > 0.0)
        })
    }

    fn routed_pairs_for(&self, channel: ChannelId) -> Vec<usize> {
        if Self::matrix_source_index(channel).is_none() {
            return Vec::new();
        }
        (0..PAIRS)
            .filter(|pair| self.matrix_cell_routed(channel, *pair))
            .collect()
    }

    /// Drop every routing the model holds, for Reset Mix.
    fn clear_all_routings(&mut self) {
        // The host matrix clear writes level -300, pan 0 and flags 0 for
        // every input and playback source.  The model stores the level in
        // `volumes`, the pan in `pans`/`balance` and the flag in the solo
        // scope, so all three are cleared here as one transition.
        for input in self.inputs.iter_mut() {
            input.volumes.iter_mut().for_each(|v| *v = 0.0);
            input.pans.iter_mut().for_each(|p| *p = 0);
            input.balance.iter_mut().for_each(|b| *b = 0);
        }
        for playback in self.playbacks.iter_mut() {
            playback.volumes.iter_mut().for_each(|v| *v = 0.0);
            playback.pans.iter_mut().for_each(|p| *p = 0);
            playback.balance.iter_mut().for_each(|b| *b = 0);
        }
        self.matrix_overrides.clear();
        self.cell_mutes.clear();
    }

    fn matrix_cell(&self, channel: ChannelId, block: usize) -> Option<f32> {
        if Self::matrix_source_index(channel).is_none() {
            return None;
        }
        // Only a cell with a level is routed; -inf is no routing (GUI spec
        // 8.1.1).  A mono source into a linked pair fills only its own
        // parity cell, so the other side stays blank (GUI spec 8.1.2).
        match self.cell_gain(channel, block) {
            Some(gain) if gain > 0.0 => Some(gain),
            _ => None,
        }
    }

    fn matrix_blocks_for_pair(&self, pair: usize) -> [usize; 2] {
        if self.is_uc() {
            [pair * 2, pair * 2 + 1]
        } else {
            match ucx::output_pair_dsp(pair) {
                Some(dsp) => [dsp, dsp + 1],
                None => [pair * 2, pair * 2 + 1],
            }
        }
    }

    fn has_pair_cell_override(&self, channel: ChannelId, pair: usize) -> bool {
        let Some(source) = Self::matrix_source_index(channel) else {
            return false;
        };
        let blocks = self.matrix_blocks_for_pair(pair);
        blocks
            .iter()
            .any(|block| self.matrix_overrides.contains_key(&(source, *block)))
    }

    fn set_matrix_cell(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if block >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        let gain = gain.clamp(0.0, 2.0);
        let source = Self::matrix_source_index(channel)
            .ok_or_else(|| Error::InvalidChannel("output is not a matrix source".into()))?;
        if !self.is_uc() {
            let pair = self
                .output_order()
                .get(block / 2)
                .copied()
                .ok_or_else(|| Error::InvalidChannel(format!("output block {block}")))?;
            if self.matrix_natural(channel, block) {
                match channel {
                    ChannelId::Input(i) => {
                        if let Some(slot) =
                            self.inputs.get_mut(i).and_then(|c| c.volumes.get_mut(pair))
                        {
                            *slot = gain;
                        }
                    }
                    ChannelId::Playback(i) => {
                        if let Some(slot) = self
                            .playbacks
                            .get_mut(i)
                            .and_then(|c| c.volumes.get_mut(pair))
                        {
                            *slot = gain;
                        }
                    }
                    ChannelId::Output(_) => {}
                }
            }
            let default = self.matrix_default_ucx(channel, block).unwrap_or(0.0);
            if (default - gain).abs() < 1e-6 {
                self.matrix_overrides.remove(&(source, block));
            } else {
                self.matrix_overrides.insert((source, block), gain);
            }
            let source_kind = match channel {
                ChannelId::Input(i) => Source::Input(i),
                ChannelId::Playback(i) => Source::Playback(self.playbacks[i].id),
                ChannelId::Output(_) => {
                    return Err(Error::InvalidChannel(
                        "output is not a matrix source".into(),
                    ))
                }
            };
            self.record_routing(source, block / 2, gain);
            return self.ucx_write_matrix(
                block as u8,
                source_kind,
                (gain * self.trim_gain(channel)) as f64,
            );
        }
        self.uc_write_matrix(block, source, gain * self.trim_gain(channel))?;
        if self.matrix_natural(channel, block) {
            let pair = block / 2;
            match channel {
                ChannelId::Input(i) => {
                    if let Some(slot) = self.inputs.get_mut(i).and_then(|c| c.volumes.get_mut(pair))
                    {
                        *slot = gain;
                    }
                }
                ChannelId::Playback(i) => {
                    if let Some(slot) = self
                        .playbacks
                        .get_mut(i)
                        .and_then(|c| c.volumes.get_mut(pair))
                    {
                        *slot = gain;
                    }
                }
                ChannelId::Output(_) => {}
            }
            self.matrix_overrides.remove(&(source, block));
        } else if self
            .matrix_default(channel, block)
            .is_some_and(|default| (default - gain).abs() < 1e-6)
        {
            self.matrix_overrides.remove(&(source, block));
        } else {
            self.matrix_overrides.insert((source, block), gain);
        }
        Ok(())
    }

    fn set_split_source_fader(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if self.is_uc() {
            // The UC fader path is different; this leaf is captured on the
            // UCX only.
            return Ok(());
        }
        if block >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        let ChannelId::Input(index) = channel else {
            // The playback split-fader leaf is not captured yet.
            return Ok(());
        };
        if index >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {index}")));
        }
        let tenths = ucx::linear_to_tenths(gain.clamp(0.0, 2.0)) as i16;
        let word = ucx::fader_split_level(tenths);
        let table = ucx::fader_table_reg(block as u8, index);
        self.write_word(table, word)
    }

    fn set_matrix_coefficient(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if block >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        let gain = gain.clamp(0.0, 2.0);
        let source = Self::matrix_source_index(channel)
            .ok_or_else(|| Error::InvalidChannel("output is not a matrix source".into()))?;
        // A linked source pair into a linked destination pair owns the
        // full 2x2 routing (the pair writers' law): one pair coefficient
        // expands through the pair width/MS law.  Writing the same gain
        // to all four cells would sum both members into both ears.
        let dest_pair = (0..PAIRS).find(|&pair| self.matrix_blocks_for_pair(pair).contains(&block));
        let linked_pair = match channel {
            ChannelId::Input(i) => Some((i & !1, self.input_pair_linked(i / 2))),
            ChannelId::Playback(i) => Some((i & !1, self.playback_linked(i / 2))),
            ChannelId::Output(_) => None,
        };
        let expand_pair = match linked_pair {
            Some((base, true)) => match dest_pair {
                Some(pair) if self.output_linked(pair) => Some((base, pair)),
                _ => None,
            },
            _ => None,
        };
        if let Some((base, pair)) = expand_pair {
            let other = base ^ 1;
            let blocks = self.matrix_blocks_for_pair(pair);
            if !self.is_uc() {
                let (width, ms_proc, gl, gr) = match channel {
                    ChannelId::Input(_) => (
                        self.inputs[base].width,
                        self.inputs[base].ms_proc,
                        gain * self.dest_trim(ChannelId::Input(base), pair * 2),
                        gain * self.dest_trim(ChannelId::Input(other), pair * 2 + 1),
                    ),
                    _ => (
                        self.playbacks[base].width,
                        self.playbacks[base].ms_proc,
                        gain * self.dest_trim(ChannelId::Playback(base), pair * 2),
                        gain * self.dest_trim(ChannelId::Playback(other), pair * 2 + 1),
                    ),
                };
                let [ll, lr, rl, rr] = width_ms_coefficients(gl, gr, width, ms_proc);
                let (ll, lr, rl, rr) = if matches!(channel, ChannelId::Playback(_)) {
                    let sl = self.playback_phase_sign(base);
                    let sr = self.playback_phase_sign(other);
                    (ll * sl, lr * sr, rl * sl, rr * sr)
                } else {
                    (ll, lr, rl, rr)
                };
                let src = |idx: usize| match channel {
                    ChannelId::Input(_) => Source::Input(idx),
                    _ => Source::Playback(self.playbacks[idx].id),
                };
                self.ucx_write_matrix(blocks[0] as u8, src(base), ll as f64)?;
                self.ucx_write_matrix(blocks[0] as u8, src(other), lr as f64)?;
                self.ucx_write_matrix(blocks[1] as u8, src(base), rl as f64)?;
                return self.ucx_write_matrix(blocks[1] as u8, src(other), rr as f64);
            }
            let (width, ms_proc, gl, gr) = match channel {
                ChannelId::Input(_) => (
                    self.inputs[base].width,
                    self.inputs[base].ms_proc,
                    gain * self.trim_gain(ChannelId::Input(base)),
                    gain * self.trim_gain(ChannelId::Input(other)),
                ),
                _ => (
                    self.playbacks[base].width,
                    self.playbacks[base].ms_proc,
                    gain * self.trim_gain(ChannelId::Playback(base)),
                    gain * self.trim_gain(ChannelId::Playback(other)),
                ),
            };
            let [ll, lr, rl, rr] = width_ms_coefficients(gl, gr, width, ms_proc);
            let (ll, lr, rl, rr) = if matches!(channel, ChannelId::Playback(_)) {
                let sl = self.playback_phase_sign(base);
                let sr = self.playback_phase_sign(other);
                (ll * sl, lr * sr, rl * sl, rr * sr)
            } else {
                (ll, lr, rl, rr)
            };
            let src = |idx: usize| Self::matrix_source_index(match channel {
                ChannelId::Input(_) => ChannelId::Input(idx),
                _ => ChannelId::Playback(idx),
            }).unwrap_or(0);
            self.uc_write_matrix(blocks[0], src(base), ll)?;
            self.uc_write_matrix(blocks[0], src(other), lr)?;
            self.uc_write_matrix(blocks[1], src(base), rl)?;
            return self.uc_write_matrix(blocks[1], src(other), rr);
        }
        if !self.is_uc() {
            let source_kind = match channel {
                ChannelId::Input(i) => Source::Input(i),
                ChannelId::Playback(i) => Source::Playback(self.playbacks[i].id),
                ChannelId::Output(_) => {
                    return Err(Error::InvalidChannel(
                        "output is not a matrix source".into(),
                    ))
                }
            };
            let gain = match channel {
                ChannelId::Playback(i) => gain * self.playback_phase_sign(i),
                _ => gain,
            };
            return self.ucx_write_matrix(block as u8, source_kind, gain as f64);
        }
        let gain = match channel {
            ChannelId::Playback(i) => gain * self.playback_phase_sign(i),
            _ => gain,
        };
        self.uc_write_matrix(block, source, gain)
    }

    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        let batch = self.begin_write_batch();
        let pan = pan.clamp(-100, 100);
        match channel {
            ChannelId::Input(idx) => {
                if idx >= self.inputs.len() || output >= PAIRS {
                    return Err(Error::InvalidChannel(format!("input {idx}/{output}")));
                }
                self.inputs[idx].pans[output] = pan;
                self.clear_mono_input_cells(idx);
                self.clear_pair_overrides(ChannelId::Input(idx), output);
                if self.input_pair_linked(idx / 2) {
                    self.inputs[idx ^ 1].pans[output] = pan;
                }
                if self.muted.contains(&ChannelId::Input(idx)) {
                    if let Some((_, pans)) = self.mute_saved.get_mut(&ChannelId::Input(idx)) {
                        if let Some(slot) = pans.get_mut(output) {
                            *slot = pan;
                        }
                    }
                    return Ok(());
                }
                let volume = self.inputs[idx].volumes[output];
                if self.is_uc() {
                    self.uc_write_input(idx, output, volume)?;
                } else if !self.output_linked(output) {
                    // A split cell pan writes no device word: the
                    // destination side is the pan, and the split cells
                    // carry their own gains (written by the cell law).
                    // Rewriting the pair fader and matrix from the
                    // pair volumes here would overwrite those cells
                    // (a stored pan of ∓100 zeroes one member) and the
                    // unit mirrors the result into the stand-alone
                    // input-mix record the startup comparison reads.
                    // The pans leaves above are updated; the device
                    // write is skipped.  This holds for split sources
                    // too: their per-side cells already carry the
                    // gains the pan would split.
                } else {
                    self.ucx_write_input(idx, output, volume)?;
                }
            }
            ChannelId::Playback(idx) => {
                if idx >= self.playbacks.len() || output >= PAIRS {
                    return Err(Error::InvalidChannel(format!("playback {idx}/{output}")));
                }
                self.playbacks[idx].pans[output] = pan;
                let linked = self.playback_linked(idx / 2);
                if linked {
                    self.playbacks[idx ^ 1].pans[output] = pan;
                }
                self.clear_pair_overrides(ChannelId::Playback(idx), output);
                if self.muted.contains(&ChannelId::Playback(idx)) {
                    for channel in [idx, if linked { idx ^ 1 } else { idx }] {
                        if let Some((_, pans)) =
                            self.mute_saved.get_mut(&ChannelId::Playback(channel))
                        {
                            if let Some(slot) = pans.get_mut(output) {
                                *slot = pan;
                            }
                        }
                    }
                    return Ok(());
                }
                if self.is_uc() {
                    let volume = self.playbacks[idx].volumes[output];
                    self.uc_write_playback(idx, output, volume)?;
                    if linked {
                        let other = idx ^ 1;
                        let volume = self.playbacks[other].volumes[output];
                        self.uc_write_playback(other, output, volume)?;
                    }
                } else if !self.output_linked(output) {
                    // Split destination: a split cell pan writes no
                    // device word; the split cells carry their own
                    // gains.  See the input branch.
                } else if linked {
                    // UCX pair gains apply the stored pan at write time
                    // (ucx_write_playback_pair): rewrite the pair matrix.
                    self.ucx_write_playback_pair(idx & !1, output)?;
                } else {
                    let volume = self.playbacks[idx].volumes[output];
                    self.ucx_write_playback(idx, output, volume)?;
                }
            }
            ChannelId::Output(idx) => {
                if !self.output_balance_supported() || idx >= self.outputs.len() {
                    return Ok(());
                }
                let pair = idx / 2;
                let left = pair * 2;
                let right = left + 1;
                if self.is_uc() {
                    // The UC has no balance register: balance is the
                    // difference between the pair's two volumes, so a split
                    // pair has none.
                    if !self.output_linked(pair) {
                        return Ok(());
                    }
                    let current = self.outputs[left].volume.max(self.outputs[right].volume);
                    let (gl, gr) = output_balance_to_volumes(current, pan);
                    self.outputs[left].volume = gl;
                    self.outputs[right].volume = gr;
                    // The stored balance survives a silent pair so the
                    // fader can restore both sides on the way up.
                    self.outputs[left].balance = pan;
                    self.outputs[right].balance = pan;
                    if self.outputs[left].mute || self.outputs[right].mute {
                        self.output_mute_saved.insert(left, gl);
                        self.output_mute_saved.insert(right, gr);
                        return Ok(());
                    }
                    self.uc_write_output_volume(left, gl)?;
                    self.uc_write_output_master_banks(left, gl)?;
                    self.uc_write_output_volume(right, gr)?;
                    self.uc_write_output_master_banks(right, gr)?;
                } else {
                    // UCX: balance is its own register, independent of the
                    // two output volumes (measured `0xNN01`).  A linked pair
                    // writes both members; a split pair writes only the
                    // addressed mono channel, so each side keeps its own
                    // balance leaf.
                    let linked = self.output_linked(pair);
                    let targets: &[usize] = if linked { &[left, right] } else { &[idx] };
                    for &ch in targets {
                        self.outputs[ch].balance = pan;
                        let dsp = ucx::output_pair_dsp(ch / 2)
                            .ok_or_else(|| Error::InvalidChannel(format!("output {ch}")))?;
                        let channel = ucx::output_channel(dsp + ch % 2);
                        self.write_word(
                            ucx::channel_reg(channel, ucx::offset::FX_SEND_OR_BALANCE),
                            pan as i16 as u16,
                        )?;
                    }
                }
            }
        }
        finish_live_batch(batch, Ok(()))
    }

    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> {
        match channel {
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .and_then(|c| c.pans.get(output))
                .copied()
                .ok_or_else(|| Error::InvalidChannel(format!("input {idx}/{output}"))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .and_then(|c| c.pans.get(output))
                .copied()
                .ok_or_else(|| Error::InvalidChannel(format!("playback {idx}/{output}"))),
            ChannelId::Output(idx) => {
                if !self.output_balance_supported() || !self.output_linked(idx / 2) {
                    return Ok(0);
                }
                if self.is_uc() {
                    let left = idx & !1;
                    let right = left + 1;
                    Ok(output_balance_from_volumes(
                        self.outputs[left].volume,
                        self.outputs[right].volume,
                    ))
                } else {
                    Ok(self.outputs.get(idx).map(|o| o.balance).unwrap_or(0))
                }
            }
        }
    }

    fn set_input_pair_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        if !self.is_uc() {
            let steps = if linked {
                totalcontrol_protocol::UCXUFX_INPUT_LINK_ON.steps
            } else {
                totalcontrol_protocol::UCXUFX_INPUT_LINK_OFF.steps
            };
            return self.execute_input_link_steps(steps, pair, linked);
        }
        let (left, right) = (pair * 2, pair * 2 + 1);
        if !self.is_uc() {
            self.ucx_write_input_stereo(left, linked)?;
            self.ucx_write_input_stereo(right, linked)?;
        }
        let saved = self.inputs.get(left).cloned();
        {
            let v = &mut self.settings.input_pair_link;
            if v.len() <= pair {
                v.resize(pair + 1, true);
            }
            v[pair] = linked;
        }
        if let Some(saved) = saved {
            if linked {
                // Write the odd channel's device registers on the link
                // transition.  The strip copy below then makes the model
                // match the host on both link and split.
                let _ = self.set_mute(ChannelId::Input(right), saved.mute);
                let _ = self.set_solo(ChannelId::Input(right), saved.solo);
                if saved.channel_type == ChannelType::Mic {
                    let _ = self.set_input_phantom(left, saved.phantom);
                }
                if saved.has_pad {
                    let _ = self.set_input_pad(left, saved.pad);
                }
                if saved.has_instrument {
                    let _ = self.set_input_instrument(left, saved.instrument);
                }
                if let Some(gain) = saved.gain {
                    let _ = self.set_input_gain(left, gain);
                }
                if let Some(level) = saved.level {
                    if !self.is_uc() {
                        let _ = self.set_input_level(right, level);
                        let _ = self.set_input_level(left, level);
                    }
                }
                if !self.is_uc() && left < 2 {
                    let _ = self.set_autoset(right, saved.autoset);
                    let _ = self.set_autoset(left, saved.autoset);
                }
                if let Some(eq) = saved.eq {
                    let _ = self.apply_input_eq(right, &eq);
                }
                if let Some(dynamics) = saved.dynamics {
                    let _ = self.set_dynamics(ChannelId::Input(right), &dynamics);
                }
                let _ = self.set_channel_fx_send(ChannelId::Input(right), saved.fx_send_db);
            }
        }
        if linked {
            // A re-link keeps the even channel's pair-shared strip and
            // discards the odd channel's edits.  A split reveals each
            // channel's own strip.
            mirror_input_strip(self.inputs_mut(), pair);
        }
        // The linked balance is derived from the two channel volumes, as
        // on an output pair.  A linked source centres the balance; a split
        // source is hard left/right on a linked destination and centred on
        // a split destination.
        self.refresh_source_pans(ChannelId::Input(left), ChannelId::Input(right), linked);
        Ok(())
    }

    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        let was_linked = self.output_linked(pair);
        if was_linked == linked {
            return Ok(());
        }
        let (left, right) = (pair * 2, pair * 2 + 1);
        let left_volume = self.outputs[left].volume;
        let right_volume = self.outputs[right].volume;
        if !self.is_uc() {
            // UCX link transitions run as protocol-table sequences.
            let steps = if linked {
                totalcontrol_protocol::UCXUFX_LINK_ON.steps
            } else {
                totalcontrol_protocol::UCXUFX_LINK_OFF.steps
            };
            return self.execute_output_link_steps(
                steps,
                pair,
                linked,
                left_volume,
                self.outputs[left].balance,
            );
        }
        // TotalMix keeps the even member of a split pair authoritative.  A
        // join makes the linked pair the even fader volume and balance; a
        // split reveals those same two values on both mono members.
        // Balance is its own leaf: it is neither derived from the two
        // volumes nor flattened into them.
        let pair_volume = if self.is_uc() {
            // The UC has no balance register; its balance is the difference
            // between the two volumes, so the louder side is the pair level.
            left_volume.max(right_volume)
        } else {
            left_volume
        };
        let balance = if self.is_uc() {
            // The UC fader balance is the volume ratio.
            output_balance_from_volumes(left_volume, right_volume)
        } else {
            self.outputs[left].balance
        };
        if !self.is_uc() {
            self.ucx_write_output_stereo(left, linked)?;
            self.ucx_write_output_stereo(right, linked)?;
        }
        let saved_output = self.outputs.get(left).cloned();
        let saved_mute = saved_output.as_ref().map(|o| o.mute);
        {
            let v = &mut self.settings.output_link;
            if v.len() <= pair {
                v.resize(pair + 1, true);
            }
            v[pair] = linked;
        }
        if linked {
            self.fold_pair_sources(pair)?;
        }
        if linked {
            // Loopback, Talkback receive and No Trim are pair controls in
            // the linked view.  TotalMix copies the left side over the right
            // when the pair is linked.
            let loopback = self.outputs[left].loopback;
            let talkback = self.outputs[left].talkback;
            let no_trim = self.outputs[left].no_trim;
            if self.outputs[right].loopback != loopback {
                self.set_loopback(pair, loopback)?;
            }
            if self.outputs[right].talkback != talkback {
                self.set_talkback_receive(right, talkback)?;
            }
            if self.outputs[right].no_trim != no_trim {
                self.set_no_trim(right, no_trim)?;
            }
            if let Some(mute) = saved_mute {
                self.set_mute(ChannelId::Output(right), mute)?;
            }
            if let Some(saved) = saved_output {
                if let Some(eq) = saved.eq {
                    self.set_output_eq(right, &eq)?;
                }
                if let Some(dynamics) = saved.dynamics {
                    self.set_dynamics(ChannelId::Output(right), &dynamics)?;
                }
                // Copying the left side's FX return onto the right is a
                // within-pair stereo link, not a Main/Speaker B move.
                self.speaker_b_coupling_suppressed = true;
                let _ = self.set_fx_return(right, saved.fx_return_db);
                self.speaker_b_coupling_suppressed = false;
            }
            if self.is_uc() {
                // No balance register: the derived balance rebuilds both
                // volumes from the pair level.
                self.set_pan(ChannelId::Output(left), 0, balance)?;
            } else {
                // UCX: both members carry the even fader volume and the
                // even balance.  The odd member's split values are discarded.
                self.set_volume(ChannelId::Output(left), 0, pair_volume)?;
                self.set_volume(ChannelId::Output(right), 0, pair_volume)?;
                self.set_pan(ChannelId::Output(left), 0, balance)?;
                self.set_pan(ChannelId::Output(right), 0, balance)?;
            }
        } else if !self.is_uc() {
            self.reset_pair_block_balances(pair);
            // UCX split: both mono members keep the linked volume and
            // balance.  The even member is authoritative; the join already
            // discarded the odd member's earlier split values.
            self.set_volume(ChannelId::Output(left), 0, pair_volume)?;
            self.set_volume(ChannelId::Output(right), 0, pair_volume)?;
            self.set_pan(ChannelId::Output(left), 0, balance)?;
            self.set_pan(ChannelId::Output(right), 0, balance)?;
        }
        Ok(())
    }

    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        match channel {
            ChannelId::Output(idx) => {
                if idx >= BLOCKS {
                    return Err(Error::InvalidChannel(format!("output {idx}")));
                }
                if mute {
                    let saved = self.outputs[idx].volume;
                    self.output_mute_saved.entry(idx).or_insert(saved);
                    if self.is_uc() {
                        self.uc_write_output_volume(idx, 0.0)?;
                        // The `0x12` master is the copy that survives an
                        // engine restart; mute it too, not just the display
                        // code.
                        self.uc_write_output_master(idx, 0.0)?;
                    } else {
                        self.ucx_write_output_mute(idx, true)?;
                    }
                } else {
                    if let Some(saved) = self.output_mute_saved.remove(&idx) {
                        if self.is_uc() {
                            self.uc_write_output_volume(idx, saved)?;
                            self.uc_write_output_master(idx, saved)?;
                        } else {
                            self.ucx_write_output_mute(idx, false)?;
                        }
                        self.outputs[idx].volume = saved;
                    } else if !self.is_uc() {
                        self.ucx_write_output_mute(idx, false)?;
                    }
                }
                self.outputs[idx].mute = mute;
                if !self.is_uc() && self.settings.main_out == Some(idx / 2) {
                    self.write_monitor_flags()?;
                }
            }
            ChannelId::Input(idx) => {
                if idx >= self.inputs.len() {
                    return Err(Error::InvalidChannel(format!("input {idx}")));
                }
                if mute {
                    if !self.is_uc() {
                        self.write_word(
                            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::MUTE_OR_FADER),
                            1,
                        )?;
                    }
                    let saved = (
                        self.inputs[idx].volumes.clone(),
                        self.inputs[idx].pans.clone(),
                    );
                    self.mute_saved.insert(channel, saved);
                    // Mark muted first so the send staging writes the
                    // zero-effective sends (silence) while the fader
                    // records keep the stored levels: the unit mirrors
                    // the fader records into the stand-alone records the
                    // startup comparison reads, and a muted channel's
                    // stored sends must survive a mute/unmute cycle.
                    self.muted.insert(channel);
                    for p in 0..PAIRS {
                        self.clear_mono_input_cells(idx);
                        self.clear_pair_overrides(ChannelId::Input(idx), p);
                        self.write_input_send(idx, p)?;
                    }
                } else {
                    if let Some((volumes, pans)) = self.mute_saved.remove(&channel) {
                        self.muted.remove(&channel);
                        self.inputs[idx].pans.clone_from(&pans);
                        for (p, volume) in volumes.iter().enumerate().take(PAIRS) {
                            self.apply_input_volume(idx, p, *volume)?;
                        }
                    }
                    if !self.is_uc() {
                        self.write_word(
                            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::MUTE_OR_FADER),
                            0,
                        )?;
                    }
                }
                self.inputs[idx].mute = mute;
            }
            ChannelId::Playback(idx) => {
                if idx >= self.playbacks.len() {
                    return Err(Error::InvalidChannel(format!("playback {idx}")));
                }
                if mute {
                    let saved = self.playbacks[idx].volumes.clone();
                    self.mute_saved
                        .insert(channel, (saved.clone(), vec![0; PAIRS]));
                    // See the input branch: mark the channel muted only after
                    // the zero writes, or `mute_saved` would hold zeroes and
                    // the second press would drop the fader to zero.
                    for p in 0..PAIRS {
                        let volume = self.playbacks[idx].volumes[p];
                        self.apply_playback_volume(idx, p, 0.0)?;
                        self.playbacks[idx].volumes[p] = volume;
                    }
                    self.muted.insert(channel);
                } else if let Some((volumes, _)) = self.mute_saved.remove(&channel) {
                    self.muted.remove(&channel);
                    for (p, volume) in volumes.iter().enumerate().take(PAIRS) {
                        self.apply_playback_volume(idx, p, *volume)?;
                    }
                }
                self.playbacks[idx].mute = mute;
            }
        }
        Ok(())
    }

    fn mute(&self, channel: ChannelId) -> Result<bool, Error> {
        match channel {
            ChannelId::Output(idx) => self
                .outputs
                .get(idx)
                .map(|o| o.mute)
                .ok_or_else(|| Error::InvalidChannel(format!("output {idx}"))),
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .map(|c| c.mute)
                .ok_or_else(|| Error::InvalidChannel(format!("input {idx}"))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .map(|c| c.mute)
                .ok_or_else(|| Error::InvalidChannel(format!("playback {idx}"))),
        }
    }

    fn factory_channel_name(&self, channel: ChannelId) -> Option<String> {
        self.profile().factory_channel_name(channel)
    }

    fn reset_names(&mut self) -> Result<(), Error> {
        let channels = self.profile().channels;
        for (index, spec) in channels.inputs.iter().enumerate() {
            if let Some(channel) = self.inputs.get_mut(index) {
                channel.name = spec.name.to_string();
            }
        }
        for (pair, spec) in channels.playback_pairs.iter().enumerate() {
            if let Some(channel) = self.playbacks.get_mut(pair * 2) {
                channel.name = spec.left.to_string();
            }
            if let Some(channel) = self.playbacks.get_mut(pair * 2 + 1) {
                channel.name = spec.right.to_string();
            }
        }
        for (pair, spec) in channels.outputs.iter().enumerate() {
            if let Some(channel) = self.outputs.get_mut(pair * 2) {
                channel.name = spec.left.to_string();
            }
            if let Some(channel) = self.outputs.get_mut(pair * 2 + 1) {
                channel.name = spec.right.to_string();
            }
        }
        Ok(())
    }

    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        // Solo is a monitoring state, not a fader move.  While any channel
        // is soloed, every other input/playback send is written as zero; the
        // fader model keeps its level and unsolo restores the sends.
        if solo && self.pfl_exclusive {
            let linked = match channel {
                ChannelId::Input(index) => self.input_pair_linked(index / 2),
                ChannelId::Playback(index) => self.playback_linked(index / 2),
                ChannelId::Output(_) => false,
            };
            let cleared: Vec<ChannelId> = self
                .soloed
                .iter()
                .copied()
                .filter(|other| {
                    if *other == channel {
                        return false;
                    }
                    let same_pair = match (channel, *other) {
                        (ChannelId::Input(a), ChannelId::Input(b)) => {
                            linked && a / 2 == b / 2
                        }
                        (ChannelId::Playback(a), ChannelId::Playback(b)) => {
                            linked && a / 2 == b / 2
                        }
                        _ => false,
                    };
                    !same_pair
                })
                .collect();
            for other in cleared {
                self.set_solo(other, false)?;
            }
        }
        let was_soloed = self.soloed.contains(&channel);
        match channel {
            ChannelId::Output(idx) => {
                if let Some(o) = self.outputs.get_mut(idx) {
                    o.solo = solo;
                }
                return Ok(());
            }
            ChannelId::Input(idx) => {
                if let Some(c) = self.inputs.get_mut(idx) {
                    c.solo = solo;
                } else {
                    return Ok(());
                }
            }
            ChannelId::Playback(idx) => {
                if let Some(c) = self.playbacks.get_mut(idx) {
                    c.solo = solo;
                } else {
                    return Ok(());
                }
            }
        }
        if solo == was_soloed {
            return Ok(());
        }
        let had_solo = !self.soloed.is_empty();
        if solo {
            self.soloed.insert(channel);
        } else {
            self.soloed.remove(&channel);
        }
        // A solo change rewrites many sends.  Coalesce them into the same
        // 63-word bursts as a scene write; one paced write per cell would
        // take seconds on the UCX.
        let _batch = self.begin_write_batch();

        if solo {
            if had_solo {
                // Another solo is already active and its sends are already
                // zeroed: restore only this newly soloed channel.
                match channel {
                    ChannelId::Input(idx) => self.write_input_channel(idx)?,
                    ChannelId::Playback(idx) => self.write_playback_channel(idx)?,
                    ChannelId::Output(_) => {}
                }
            } else {
                // First solo: silence every other channel.
                for idx in 0..self.inputs.len() {
                    if channel != ChannelId::Input(idx) {
                        self.write_input_channel(idx)?;
                    }
                }
                for idx in 0..self.playbacks.len() {
                    if channel != ChannelId::Playback(idx) {
                        self.write_playback_channel(idx)?;
                    }
                }
            }
        } else if self.soloed.is_empty() {
            // Last solo released: restore every send from the model.
            for idx in 0..self.inputs.len() {
                self.write_input_channel(idx)?;
            }
            for idx in 0..self.playbacks.len() {
                self.write_playback_channel(idx)?;
            }
        } else {
            // Other solos remain: this channel goes back to zero.
            match channel {
                ChannelId::Input(idx) => self.write_input_channel(idx)?,
                ChannelId::Playback(idx) => self.write_playback_channel(idx)?,
                ChannelId::Output(_) => {}
            }
        }
        Ok(())
    }

    fn solo(&self, channel: ChannelId) -> Result<bool, Error> {
        Ok(self.soloed.contains(&channel)
            || self.soloed_at.iter().any(|(scoped, _)| *scoped == channel))
    }

    fn solo_at(&self, channel: ChannelId, pair: usize) -> Result<bool, Error> {
        Ok(self.soloed.contains(&channel) || self.soloed_at.contains(&(channel, pair)))
    }

    fn set_solo_at(&mut self, channel: ChannelId, pair: usize, solo: bool) -> Result<(), Error> {
        if pair >= PAIRS {
            return Err(Error::InvalidChannel(format!("submix pair {pair}")));
        }
        if matches!(channel, ChannelId::Output(_)) {
            return self.set_solo(channel, solo);
        }
        let targets: Vec<ChannelId> = match channel {
            ChannelId::Input(idx) if self.input_pair_linked(idx / 2) => {
                let left = idx & !1;
                let mut targets = vec![ChannelId::Input(left)];
                if left + 1 < self.inputs.len() {
                    targets.push(ChannelId::Input(left + 1));
                }
                targets
            }
            ChannelId::Playback(idx) if self.playback_linked(idx / 2) => {
                let left = idx & !1;
                let mut targets = vec![ChannelId::Playback(left)];
                if left + 1 < self.playbacks.len() {
                    targets.push(ChannelId::Playback(left + 1));
                }
                targets
            }
            other => vec![other],
        };
        let _batch = self.begin_write_batch();
        for target in targets {
            let was = self.soloed_at.contains(&(target, pair));
            if was == solo {
                continue;
            }
            if solo {
                self.soloed_at.insert((target, pair));
            } else {
                self.soloed_at.remove(&(target, pair));
            }
            let any = self.soloed.contains(&target)
                || self.soloed_at.iter().any(|(scoped, _)| *scoped == target);
            match target {
                ChannelId::Input(idx) => {
                    if let Some(channel) = self.inputs.get_mut(idx) {
                        channel.solo = any;
                    }
                }
                ChannelId::Playback(idx) => {
                    if let Some(channel) = self.playbacks.get_mut(idx) {
                        channel.solo = any;
                    }
                }
                ChannelId::Output(_) => {}
            }
        }
        for idx in 0..self.inputs.len() {
            self.write_input_send(idx, pair)?;
        }
        for idx in 0..self.playbacks.len() {
            self.write_playback_send(idx, pair)?;
        }
        Ok(())
    }

    fn set_cell_mute(
        &mut self,
        channel: ChannelId,
        block: usize,
        mute: bool,
    ) -> Result<(), Error> {
        if matches!(channel, ChannelId::Output(_)) {
            return Err(Error::InvalidChannel("output is not a matrix source".into()));
        }
        if block >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        let was = self.cell_mutes.contains(&(channel, block));
        if was == mute {
            return Ok(());
        }
        if mute {
            self.cell_mutes.insert((channel, block));
        } else {
            self.cell_mutes.remove(&(channel, block));
        }
        let _batch = self.begin_write_batch();
        self.rewrite_cell_after_mute(channel, block)
    }

    fn cell_muted(&self, channel: ChannelId, block: usize) -> Result<bool, Error> {
        Ok(self.cell_mutes.contains(&(channel, block)))
    }

    fn set_output_fader_coupling_suppressed(&mut self, suppressed: bool) {
        self.output_fader_coupling_suppressed = suppressed;
    }

    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            if idx < 2 {
                self.uc_write_switch(1 << idx, on)?;
                if let Some(input) = self.inputs.get_mut(idx) {
                    input.phantom = on;
                }
                return Ok(());
            }
            return Err(Error::InvalidChannel(format!(
                "input {idx} has no phantom switch on the UC"
            )));
        }
        // UCX phantom power is bulk `NN08`, inputs 1/2 only (measured).
        if idx < 2 {
            self.ucx_write_input_48v(idx, on)?;
            if let Some(input) = self.inputs.get_mut(idx) {
                input.phantom = on;
            }
            return Ok(());
        }
        Err(Error::InvalidChannel(format!(
            "input {idx} has no phantom switch on the UCX"
        )))
    }

    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if !self.is_uc() {
            return Err(Error::InvalidChannel(
                "the UCX has no pad; it has Hi-Z on AN3/4".into(),
            ));
        }
        if (2..4).contains(&idx) {
            self.uc_write_switch(1 << (5 - idx), on)?;
            if let Some(input) = self.inputs.get_mut(idx) {
                input.pad = on;
            }
            return Ok(());
        }
        Err(Error::InvalidChannel(format!("input {idx} has no pad")))
    }

    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if !(2..4).contains(&idx) {
            return Err(Error::InvalidChannel(format!(
                "input {idx} has no instrument switch"
            )));
        }
        if self.is_uc() {
            self.uc_write_switch(1 << (7 - idx), on)?;
        } else {
            self.ucx_write_input_hiz(idx, on)?;
        }
        if let Some(input) = self.inputs.get_mut(idx) {
            input.instrument = on;
        }
        Ok(())
    }

    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        if idx >= 4 {
            return Err(Error::InvalidChannel(format!("input {idx} has no preamp")));
        }
        // Inputs 1/2 use whole dB (0..65).  Inputs 3/4 use half-dB units:
        // 0..36 on the UC, 0..24 on the UCX.  The UCX wire value is 0.1 dB.
        let max = if idx < 2 {
            65
        } else if self.is_uc() {
            36
        } else {
            24
        };
        let gain = gain.min(max);
        if self.is_uc() {
            self.vendor_out(protocol::req::PGA, gain as u16, idx as u16)?;
        } else {
            let tenths = if idx < 2 { gain * 10 } else { gain * 5 };
            self.ucx_write_input_gain(idx, tenths)?;
        }
        if let Some(input) = self.inputs.get_mut(idx) {
            input.gain = Some(gain);
        }
        Ok(())
    }

    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        let pitch = pitch_percent.clamp(-5.0, 5.0);
        self.write_pitch_clock(pitch)?;
        self.settings.pitch_percent = pitch;
        Ok(())
    }

    fn write_pitch_clock(&mut self, pitch_percent: f32) -> Result<(), Error> {
        // The pitch path follows the transport.  The ISO path mirrors the
        // Apple kext's hwSetSampleRate: one DDS word for the active base
        // family.  The interrupt path keeps the four-word clock quad from
        // the Windows/UC capture: one word per base family.
        // DDS = 0x5f5e10000000 / (base * (1 + pitch / 100)).
        let pitch = pitch_percent.clamp(-5.0, 5.0);
        let dds_for = |base: u32| {
            (0x5f5e10000000u64 as f64 / (base as f64 * (1.0 + pitch as f64 / 100.0))).round() as u64
        };
        if self.info.iso {
            let (base, family) = match self.settings.sample_rate {
                32_000 | 64_000 | 128_000 => (32_000u32, 0u16),
                44_100 | 88_200 | 176_400 => (44_100, 1),
                _ => (48_000, 2),
            };
            let dds = dds_for(base);
            return self.vendor_out(
                protocol::req::DDS,
                (dds >> 16) as u16,
                ((dds & 0xff00) as u16) | family,
            );
        }
        let bases = [32_000u32, 44_100, 48_000, 50_000];
        for (family, base) in bases.iter().enumerate() {
            let dds = dds_for(*base);
            self.vendor_out(
                protocol::req::DDS,
                (dds >> 16) as u16,
                ((dds & 0xff00) as u16) | family as u16,
            )?;
        }
        Ok(())
    }

    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        self.settings.sample_rate = rate;
        if self.is_uc() {
            // The UC's rate follows the host stream through the ALSA path;
            // nothing is written here.
            return Ok(());
        }
        if self.info.iso {
            // The ISO rate sequence is the driver's: it writes the DDS and
            // the family word at every engine start. A host family-only
            // write selects a different family without the DDS, so the
            // driver owns this transition on the ISO transport.
            return Ok(());
        }
        // Measured H82–H98 (interrupt): `0x10` wIndex 48 carries the base
        // family only, and 2x/4x reuse it (the multiplier comes from the
        // streaming alternate setting). The word is sticky, so it must be
        // written explicitly — a mixer snapshot does not set the rate.
        let word = match rate {
            32_000 => 0x0000,
            44_100 | 88_200 | 176_400 => 0x0010,
            48_000 | 96_000 | 192_000 => 0x0020,
            _ => return Ok(()),
        };
        self.vendor_out(protocol::req::SETTINGS, word, 48)?;
        Ok(())
    }

    fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        Fireface::set_sample_rate_idle(self, rate)
    }

    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        if out >= PAIRS {
            return Err(Error::InvalidChannel(format!("output pair {out}")));
        }
        if self.is_uc() {
            self.outputs[out * 2].loopback = on;
            self.outputs[out * 2 + 1].loopback = on;
            return self.uc_write_loopback_bank();
        } else {
            let dsp = ucx::output_pair_dsp(out)
                .ok_or_else(|| Error::InvalidChannel(format!("output pair {out}")))?;
            for side in 0..2 {
                self.vendor_out(protocol::req::LOOPBACK, on as u16, (dsp + side) as u16)?;
            }
        }
        self.outputs[out * 2].loopback = on;
        self.outputs[out * 2 + 1].loopback = on;
        Ok(())
    }

    fn set_loopback_channel(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        if channel >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output {channel}")));
        }
        let pair = channel / 2;
        if self.is_uc() {
            // The UC loops a stereo hardware output as a unit; a linked
            // pair moves both sides and only a split pair can loop one side.
            if self.output_linked(pair) {
                return self.set_loopback(pair, on);
            }
            self.outputs[channel].loopback = on;
            return self.uc_write_loopback_bank();
        }
        // UCX loopback is per DSP output.  A linked pair has one
        // authoritative value taken from its left side.
        if self.output_linked(pair) {
            let value = if channel % 2 == 1 {
                self.outputs[pair * 2].loopback
            } else {
                on
            };
            return self.set_loopback(pair, value);
        }
        let dsp = ucx::output_pair_dsp(pair)
            .ok_or_else(|| Error::InvalidChannel(format!("output pair {pair}")))?;
        self.vendor_out(
            protocol::req::LOOPBACK,
            on as u16,
            (dsp + channel % 2) as u16,
        )?;
        self.outputs[channel].loopback = on;
        Ok(())
    }

    fn set_ms_proc(&mut self, on: bool) -> Result<(), Error> {
        self.settings.ms_proc = on;
        Ok(())
    }

    fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <Fireface>::set_input_record(self, idx, on)
    }

    fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <Fireface>::set_input_ms_proc(self, idx, on)
    }

    fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <Fireface>::set_playback_ms_proc(self, idx, on)
    }

    fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <Fireface>::set_playback_phase(self, idx, on)
    }

    fn set_an12(&mut self, on: bool) -> Result<(), Error> {
        self.settings.an12 = on;
        Ok(())
    }

    fn set_output_mute_enable(&mut self, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            return Ok(());
        }
        self.settings.output_mute_enable = on;
        self.write_word(ucx::global::MUTE_ENABLE, on as u16)
    }

    fn write_active_pair_word(&mut self) -> Result<(), Error> {
        self.control_room_write_speaker_b_state(self.settings.speaker_b)
    }

    fn set_dim(&mut self, on: bool) -> Result<(), Error> {
        self.set_dim_with(on, -20.0)
    }

    fn set_dim_with(&mut self, on: bool, amount_db: f32) -> Result<(), Error> {
        let amount_db = amount_db.clamp(-65.0, 0.0);
        self.settings.dim_amount_db = amount_db;
        if on == self.settings.dim {
            if on && (amount_db - self.dim_amount_db).abs() > f32::EPSILON {
                return self.execute_dim_steps(
                    &totalcontrol_protocol::DIM_ADJUST.steps,
                    amount_db,
                );
            }
            return Ok(());
        }
        if !on {
            return self.execute_dim_steps(&totalcontrol_protocol::DIM_OFF.steps, amount_db);
        }
        if self.control_room_dim_pairs().is_empty() {
            return Err(Error::InvalidChannel(
                "Dim needs an assigned Main Out".into(),
            ));
        }
        self.execute_dim_steps(&totalcontrol_protocol::DIM_ON.steps, amount_db)
    }

    fn set_main_recall(&mut self, db: f32) -> Result<(), Error> {
        let Some(pair) = self.settings.main_out else {
            return Err(Error::InvalidChannel(
                "Recall needs an assigned Main Out".into(),
            ));
        };
        let left = pair * 2;
        let right = left + 1;
        if right >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("Main Out pair {pair}")));
        }
        let db = db.clamp(-65.0, 6.0);
        self.settings.recall_db = db;
        let level = db_to_linear(db);
        let linked_b = if self.speaker_b_linked {
            self.settings.main_b_out.filter(|b| *b != pair)
        } else {
            None
        };
        // Recall moves Main to the recall level; a linked Speaker B follows
        // by the same dB delta so its relative offset is preserved. The pair
        // levels are written explicitly, so the fader coupling is suppressed.
        self.speaker_b_coupling_suppressed = true;
        let result = self.execute_recall_steps(
            &totalcontrol_protocol::RECALL.steps,
            pair,
            db,
            level,
            linked_b,
        );
        self.speaker_b_coupling_suppressed = false;
        result
    }

    /// Control Room Assign: Main Out is a host-side monitor assignment on
    /// the UCX.  The physical output keeps its own submix and mode word;
    /// only the monitor state word changes.  `0xNN02` bit 1 means
    /// monitor-muted, not "this pair is Main".
    fn set_main_out(&mut self, pair: Option<usize>) -> Result<(), Error> {
        if let Some(pair) = pair {
            if pair >= BLOCKS / 2 {
                return Err(Error::InvalidChannel(format!("output pair {pair}")));
            }
            // The Control Room Main is always a stereo path.  TotalMix
            // relinks the assigned pair when it is selected while mono.
            self.set_output_linked(pair, true)?;
        }
        let previous = self.settings.main_out;
        if previous == pair {
            return Ok(());
        }
        if self.is_uc() {
            // Release live monitor actions before their target moves, but only
            // when there is an old assignment to release them from. While the
            // assignment is being established (previous None) there is no old
            // monitor state to undo; the flags are restored afterwards.
            if previous.is_some() {
                if self.talkback_active {
                    let config = self.talkback_config;
                    self.uc_set_talkback_with(false, &config)?;
                }
                if self.cue_state.is_some() {
                    self.uc_release_cue()?;
                }
                if self.settings.mono {
                    self.set_mono(false)?;
                }
                if self.settings.external_input {
                    self.set_external_input(false, None, 0.0)?;
                }
                if self.settings.dim {
                    self.set_dim(false)?;
                }
                if self.settings.speaker_b {
                    self.set_speaker_b(false)?;
                }
            }
            self.settings.main_out = pair;
            self.reconcile_control_room();
            return Ok(());
        }
        self.execute_assignment_steps(
            &totalcontrol_protocol::UCXUFX_MAIN_ASSIGN.steps,
            pair,
            previous,
        )
    }

    /// Assign Speaker B: the pair is host-side monitor bookkeeping.  The
    /// control-room state word stays `0` while Speaker B is off; assigning
    /// a pair must not set that pair's mode bit or mute it.
    fn set_main_out_b(&mut self, pair: Option<usize>) -> Result<(), Error> {
        if let Some(pair) = pair {
            if pair >= BLOCKS / 2 {
                return Err(Error::InvalidChannel(format!("output pair {pair}")));
            }
            // Speaker B is a stereo monitor path as well.
            self.set_output_linked(pair, true)?;
        }
        let previous = self.settings.main_b_out;
        if previous == pair {
            return Ok(());
        }
        if self.is_uc() {
            // Release the old Speaker B monitor state only when there is an
            // old assignment; establishing the first assignment skips it.
            if previous.is_some() {
                if self.settings.speaker_b {
                    self.set_speaker_b(false)?;
                }
                if let Some(old) = previous {
                    self.control_room_set_monitor_muted(old, false)?;
                }
            }
            self.settings.main_b_out = pair;
            if pair.is_none() {
                self.settings.speaker_b = false;
            }
            self.reconcile_control_room();
            return Ok(());
        }
        self.execute_assignment_steps(
            &totalcontrol_protocol::UCXUFX_MAINB_ASSIGN.steps,
            pair,
            previous,
        )
    }

    /// Control Room Mute FX: the assigned Main Out and Speaker B FX returns
    /// drop to `-65 dB` while it is engaged.  Only the Main pair's
    /// previous levels are saved; on release the saved Main-left level
    /// is written to both sides of the Speaker B pair as well.  Phones
    /// is not part of the monitor-speaker pair.
    fn set_mute_fx(&mut self, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Mute FX is not decoded on the UC".into(),
            ));
        }
        // Mute FX acts on the active monitor path: the Main Out pair and,
        // when assigned, the Speaker B pair.  The mute stays in effect when
        // the engineer switches between Main and Speaker B.  Phones and the
        // other outputs keep their own FX-return levels.
        let pairs = self.control_room_monitor_pairs();
        if pairs.is_empty() {
            self.settings.mute_fx = false;
            self.mute_fx_saved = None;
            return Ok(());
        }
        if on == self.settings.mute_fx {
            return Ok(());
        }
        if on {
            return self.execute_mutefx_steps(
                &totalcontrol_protocol::MUTEFX_ON.steps,
                &pairs,
            );
        }

        self.execute_mutefx_steps(&totalcontrol_protocol::MUTEFX_OFF.steps, &pairs)
    }

    /// Control Room External Input: route the selected hardware input pair
    /// into both monitor submixes (Main Out and Speaker B) at the configured
    /// gain, mute their FX returns, and set monitor flag bit 5.  Phones and
    /// the other outputs keep their mixes.
    fn set_external_input(
        &mut self,
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    ) -> Result<(), Error> {
        // Mono is part of the active monitor path.  External Input replaces
        // that path, so release Mono before the replacement and reapply it
        // to the new mix afterwards.
        let mono_active = self.settings.mono;
        if mono_active {
            self.set_mono(false)?;
        }
        let result = self.set_external_input_inner(on, source, gain_db);
        if mono_active {
            self.set_mono(true)?;
        }
        result
    }

    fn set_cue_target(&mut self, pair: Option<usize>) -> Result<(), Error> {
        if let Some(pair) = pair {
            if pair >= BLOCKS / 2 {
                return Err(Error::InvalidChannel(format!("cue target {pair}")));
            }
        }
        self.settings.cue_target_pair = pair;
        let pfl_target_changed = self.pfl_target != pair;
        if pfl_target_changed {
            // The PFL state is kept.  Restore the old target, then cue the
            // stored PFL set to the new target when PFL Mode is on.
            if let Some(saved) = self.pfl_saved.take() {
                self.restore_pfl_target(saved)?;
            }
        }
        if self.cue_state.is_some() {
            self.release_cue()?;
        }
        self.pfl_target = pair;
        if pfl_target_changed && self.pfl_mode && !self.pfl_active.is_empty() {
            if pair.is_some() {
                self.save_pfl_target()?;
                self.rewrite_pfl_target()?;
            }
        }
        Ok(())
    }

    fn set_pfl_mode(&mut self, pfl: bool, exclusive: bool) -> Result<(), Error> {
        let was = self.pfl_mode;
        self.pfl_mode = pfl;
        self.pfl_exclusive = exclusive;
        self.settings.pfl_mode = pfl;
        self.settings.pfl_exclusive = exclusive;
        // PFL Mode selects the presented control.  The PFL state is kept:
        // leaving PFL mode restores the target but keeps every PFL field;
        // entering the mode cues the stored PFL set again.
        if was && !pfl {
            if let Some(saved) = self.pfl_saved.take() {
                self.restore_pfl_target(saved)?;
            }
        } else if !was && pfl && !self.pfl_active.is_empty() {
            self.save_pfl_target()?;
            self.rewrite_pfl_target()?;
        }
        Ok(())
    }

    fn clear_pfl_except(&mut self, keep: ChannelId) {
        let (keep_index, keep_family) = match keep {
            ChannelId::Input(index) => (index, 0u8),
            ChannelId::Playback(index) => (index, 1u8),
            ChannelId::Output(_) => return,
        };
        let linked = if keep_family == 0 {
            self.input_pair_linked(keep_index / 2)
        } else {
            self.playback_linked(keep_index / 2)
        };
        let mut active: HashSet<ChannelId> = self.pfl_active.clone();
        for (index, input) in self.inputs.iter().enumerate() {
            if input.pfl {
                active.insert(ChannelId::Input(index));
            }
        }
        for (index, playback) in self.playbacks.iter().enumerate() {
            if playback.pfl {
                active.insert(ChannelId::Playback(index));
            }
        }
        let cleared: Vec<ChannelId> = active
            .into_iter()
            .filter(|active| {
                let (index, family) = match *active {
                    ChannelId::Input(index) => (index, 0u8),
                    ChannelId::Playback(index) => (index, 1u8),
                    ChannelId::Output(_) => return false,
                };
                !(linked && family == keep_family && index / 2 == keep_index / 2)
            })
            .collect();
        for channel in cleared {
            self.set_pfl_state(channel, false);
        }
    }

    fn set_pfl(&mut self, channel: ChannelId, on: bool) -> Result<(), Error> {
        let (idx, family) = match channel {
            ChannelId::Input(idx) => (idx, 0u8),
            ChannelId::Playback(idx) => (idx, 1u8),
            ChannelId::Output(_) => return Ok(()),
        };
        let count = if family == 0 {
            self.inputs.len()
        } else {
            self.playbacks.len()
        };
        if idx >= count {
            return Err(Error::InvalidChannel(format!("{channel:?}")));
        }
        let _batch = self.begin_write_batch();
        if on {
            if self.cue_state.is_some() {
                self.release_cue()?;
            }
            if self.pfl_exclusive {
                let linked = if family == 0 {
                    self.input_pair_linked(idx / 2)
                } else {
                    self.playback_linked(idx / 2)
                };
                let cleared: Vec<ChannelId> = self
                    .pfl_active
                    .iter()
                    .copied()
                    .filter(|active| {
                        let (other, other_family) = match *active {
                            ChannelId::Input(i) => (i, 0u8),
                            ChannelId::Playback(i) => (i, 1u8),
                            ChannelId::Output(_) => return false,
                        };
                        !(linked && other_family == family && other / 2 == idx / 2)
                    })
                    .collect();
                for active in cleared {
                    self.set_pfl_state(active, false);
                }
            }
            self.set_pfl_state(channel, true);
            if self.pfl_mode {
                if self.pfl_saved.is_none() {
                    self.save_pfl_target()?;
                }
                self.rewrite_pfl_target()?;
            }
        } else {
            self.set_pfl_state(channel, false);
            if self.pfl_mode {
                if self.pfl_active.is_empty() {
                    self.release_pfl()?;
                } else {
                    self.rewrite_pfl_target()?;
                }
            }
        }
        Ok(())
    }

    fn set_speaker_b(&mut self, on: bool) -> Result<(), Error> {
        // Turning Speaker B on needs a Main and a Speaker B assignment to
        // switch between. Turning it off only clears the flag, so it tolerates
        // a missing assignment (e.g. while the assignment is being established
        // at startup, before the monitor flags are restored).
        if on {
            if self.settings.main_out.is_none() {
                return Err(Error::InvalidChannel(
                    "Speaker B needs an assigned Main Out".into(),
                ));
            }
            if self.settings.main_b_out.is_none() {
                return Err(Error::InvalidChannel(
                    "Speaker B needs an assigned output".into(),
                ));
            }
        }
        if on == self.settings.speaker_b {
            // Enforce the monitor mutes for the current state: a scene restore
            // or an older session can leave the inactive pair unmuted.
            self.reconcile_control_room();
            return Ok(());
        }
        self.execute_speaker_b_steps(&totalcontrol_protocol::SPEAKER_B_SWITCH.steps, on)
    }

    fn set_mono(&mut self, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            if on && self.cue_state.is_some() {
                self.uc_release_cue()?;
            }
            return self.uc_set_mono(on);
        }
        // Monitor flags: bit 0 Talkback, bit 1 Mono Main Out.  The mask
        // word is 0x83ff while Mono is active and 0xffff when it is idle.
        if on && self.cue_state.is_some() {
            self.release_cue()?;
        }
        self.settings.mono = on;
        let flags = self.monitor_flags() & !2 | ((on as u16) << 1);
        let mask = if on { 0x83ff } else { self.idle_monitor_mask() };
        self.write_monitor_words(flags, mask)?;
        Ok(())
    }

    fn set_speaker_b_linked(&mut self, on: bool) -> Result<(), Error> {
        // The link is a fader-group coupling, not a level copy: engaging it
        // keeps the pair's existing relative offset. `couple_speaker_b`
        // preserves that offset on every later Main or Speaker B move, so no
        // level is written here.
        self.speaker_b_linked = on;
        self.settings.speaker_b_linked = on;
        Ok(())
    }

    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "EQ + D for record does not exist on the UC".into(),
            ));
        }
        // Control register bit 8 is the inverse of the dialog's option.
        self.ucx_control_bits(if on { 0 } else { 0x0100 }, 0x0100)?;
        // The options-word read form carries the bit; verify the write.
        self.read_ucx_settings();
        if self.settings.eq_for_record != on {
            return Err(Error::Io(std::io::Error::other(
                "EQ + D for record did not read back",
            )));
        }
        Ok(())
    }

    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.settings.optical_out_spdif = spdif;
        if self.is_uc() {
            self.uc_write_options()?;
            self.read_uc_settings();
        } else {
            // Optical format is bit 10 of the settings word, not an index:
            // set means SPDIF, clear means ADAT.
            self.ucx_write_options()?;
            self.read_ucx_settings();
        }
        if self.settings.optical_out_spdif != spdif {
            return Err(Error::Io(std::io::Error::other(
                "optical output format did not read back",
            )));
        }
        Ok(())
    }

    fn set_cue(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        if channel >= BLOCKS {
            return Err(Error::InvalidChannel(format!("output {channel}")));
        }
        let pair = channel / 2;
        if self.is_uc() {
            // The UC keeps its pair-level Cue path; the base channel is the
            // cue source.
            return self.uc_set_cue(pair, on);
        }
        if !on {
            if self
                .cue_state
                .as_ref()
                .is_some_and(|(source, _, _)| *source == channel)
            {
                self.release_cue()?;
            }
            return Ok(());
        }
        if self.cue_state.is_some() {
            self.release_cue()?;
        }
        let target = self
            .pfl_target
            .ok_or_else(|| Error::InvalidChannel("Cue needs a Cue/PFL target".into()))?;
        if target == pair {
            // Cueing the target pair itself forces CueChannel to -1 in
            // TMFX: the previous cue was released above, nothing engages
            // (model_setter 0x0018 branch substitutes -1.0).
            for output in &mut self.outputs {
                output.cue = false;
            }
            return Ok(());
        }
        self.execute_cue_steps(&totalcontrol_protocol::UCXUFX_CUE_ON.steps, channel, target, &[])
    }

    fn cue(&self) -> Option<usize> {
        self.cue_state.as_ref().map(|(source, _, _)| {
            if self.is_uc() {
                // The UC stores the source pair.
                *source * 2
            } else {
                *source
            }
        })
    }

    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        self.settings.input_link = linked;
        Ok(())
    }

    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        let db = db.clamp(-65.0, 0.0);
        let volumes = match channel {
            ChannelId::Input(idx) => {
                let c = self
                    .inputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("input {idx}")))?;
                c.trim = db;
                c.volumes.clone()
            }
            ChannelId::Playback(idx) => {
                let c = self
                    .playbacks
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("playback {idx}")))?;
                c.trim = db;
                c.volumes.clone()
            }
            ChannelId::Output(_) => {
                return Err(Error::InvalidChannel(
                    "trim applies to inputs and playbacks".into(),
                ))
            }
        };
        // Rewrite the sends that carry signal so the device picks up the
        // new gain.  Silent sends stay silent and need no write.
        for (out, v) in volumes.iter().enumerate() {
            if *v > 0.0 {
                self.set_volume(channel, out, *v)?;
            }
        }
        Ok(())
    }

    fn apply_binding(
        &mut self,
        binding: &totalcontrol_protocol::FieldBinding,
        channel: ChannelId,
        dest: Option<u8>,
        scalar: totalcontrol_protocol::Scalar,
    ) -> Result<(), Error> {
        Fireface::apply_binding(self, binding, channel, dest, scalar)
    }

    fn set_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        if idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        }
        if self.is_uc() {
            self.uc_write_phase(idx, invert)?;
            self.inputs[idx].phase = invert;
            // The odd member's phase is the even member's `phase_r`
            // readout; keep the pair fields in step.
            if idx % 2 == 1 {
                self.inputs[idx - 1].phase_r = invert;
            }
            return Ok(());
        }
        self.ucx_write_input_phase(idx, invert)?;
        self.inputs[idx].phase = invert;
        if idx % 2 == 1 {
            self.inputs[idx - 1].phase_r = invert;
        }
        Ok(())
    }

    fn set_input_phase_right(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Right input phase is not mapped on the UC".into(),
            ));
        }
        if idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        }
        self.write_word(
            ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_PHASE) + 0x100,
            invert as u16,
        )?;
        self.inputs[idx].phase_r = invert;
        // The register written is the odd member's own phase register;
        // its channel field carries the same value.
        if idx % 2 == 0 {
            if let Some(partner) = self.inputs.get_mut(idx + 1) {
                partner.phase = invert;
            }
        }
        Ok(())
    }

    fn set_input_gain_right(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        if self.is_uc() {
            // The UC has one PGA per input.  The right side of a linked
            // preamp pair is the odd input, so the right readout writes the
            // ordinary `0x1a` gain for `idx + 1`.
            if idx % 2 != 0 || idx + 1 >= 4 {
                return Err(Error::InvalidChannel(format!(
                    "input {idx} has no right preamp"
                )));
            }
            return self.set_gain(idx + 1, gain);
        }
        if idx >= 4 {
            return Err(Error::InvalidChannel(format!("input {idx} has no preamp")));
        }
        let max = if idx < 2 { 65 } else { 24 };
        let gain = gain.min(max);
        let tenths = if idx < 2 { gain * 10 } else { gain * 5 };
        self.ucx_write_input_gain_right(idx, tenths)?;
        if let Some(input) = self.inputs.get_mut(idx) {
            input.gain_right = Some(gain);
        }
        // The right-side register is the odd channel's gain.  Keep the
        // channel model in step so a linked-pair display can read either
        // side.
        if idx % 2 == 0 {
            if let Some(right) = self.inputs.get_mut(idx + 1) {
                right.gain = Some(gain);
            }
        }
        Ok(())
    }

    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        Fireface::set_talkback_receive(self, output, on)
    }

    fn talkback_active(&self) -> Option<bool> {
        Some(self.talkback_active)
    }

    fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        Fireface::set_talkback(self, on)
    }

    fn set_talkback_with(
        &mut self,
        on: bool,
        config: &TalkbackConfig,
    ) -> Result<(), Error> {
        Fireface::set_talkback_with(self, on, config)
    }

    fn set_output_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        // `base + 0x07` / `base + 0x107`: one word per side, no send
        // recompute (measured Q103).
        if idx >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output {idx}")));
        }
        if self.is_uc() {
            let out = &mut self.outputs[idx];
            if idx % 2 == 0 {
                out.phase_l = invert;
            } else {
                out.phase_r = invert;
            }
            self.uc_rewrite_output_block(idx)?;
            return Ok(());
        }
        let dsp = ucx::output_pair_dsp(idx / 2)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        let channel = ucx::output_channel(dsp + idx % 2);
        self.write_word(
            ucx::channel_reg(channel, ucx::offset::GAIN_REFLEVEL_OR_PHASE),
            invert as u16,
        )?;
        let out = &mut self.outputs[idx];
        if idx % 2 == 0 {
            out.phase_l = invert;
        } else {
            out.phase_r = invert;
        }
        Ok(())
    }

    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output {idx}")));
        }
        let pair = idx / 2;
        let linked = self.output_linked(pair);
        let on = if linked && idx % 2 == 1 {
            self.outputs[pair * 2].no_trim
        } else {
            on
        };
        if linked {
            // A linked pair is one monitor destination: both sides carry the
            // left side's flag.  A split pair keeps the two channels
            // independent.
            self.outputs[pair * 2].no_trim = on;
            self.outputs[pair * 2 + 1].no_trim = on;
        } else {
            self.outputs[idx].no_trim = on;
        }
        // Re-write the sends into this output so the exclusion applies to
        // what is already playing, not only to the next fader move.
        let sends: Vec<(ChannelId, f32)> = self
            .inputs
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                c.volumes
                    .get(pair)
                    .filter(|v| **v > 0.0)
                    .map(|v| (ChannelId::Input(i), *v))
            })
            .chain(self.playbacks.iter().enumerate().filter_map(|(i, c)| {
                c.volumes
                    .get(pair)
                    .filter(|v| **v > 0.0)
                    .map(|v| (ChannelId::Playback(i), *v))
            }))
            .collect();
        for (channel, volume) in sends {
            self.set_volume(channel, pair, volume)?;
        }
        Ok(())
    }

    fn set_channel_fx_send(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Per-channel FX send is not decoded on the UC".into(),
            ));
        }
        let stored = if db <= -300.0 {
            -300.0
        } else {
            db.clamp(-65.0, 0.0)
        };
        let db = stored.clamp(-65.0, 0.0);
        match channel {
            ChannelId::Input(idx) => {
                if idx >= self.inputs.len() {
                    return Err(Error::InvalidChannel(format!("input {idx}")));
                }
                // Input send is `NN01`, 0.1 dB signed (measured).
                let ch = ucx::input_channel(idx);
                self.write_word(
                    ucx::channel_reg(ch, ucx::offset::FX_SEND_OR_BALANCE),
                    (db * 10.0).round() as i16 as u16,
                )?;
                self.inputs[idx].fx_send_db = stored;
                Ok(())
            }
            ChannelId::Playback(idx) => {
                if idx >= self.playbacks.len() {
                    return Err(Error::InvalidChannel(format!("playback {idx}")));
                }
                // Playback send is the `0x47A0` family: one consecutive
                // address per channel, mirrored 0x40 higher.  -65 dB is the
                // off position and must write 0, not the tiny non-zero
                // amplitude of a -65 dB exponential.
                let mut linear = if db <= -65.0 {
                    0.0
                } else {
                    10f32.powf(db / 20.0).clamp(0.0, 1.0)
                };
                // The desktop flush expands the send per channel before
                // writing the two FX destinations: phase negates, a mono
                // channel scales by the literal 0.71 to both sides, a
                // linked pair gives the even channel both sides and the
                // odd channel only the right, and linked M/S halves with
                // the odd right negated.
                if self.playbacks[idx].phase {
                    linear = -linear;
                }
                let (left, right) = if self.playback_linked(idx / 2) {
                    if self.playbacks[idx].ms_proc {
                        let right = if idx % 2 == 0 {
                            linear * 0.5
                        } else {
                            -linear * 0.5
                        };
                        (linear * 0.5, right)
                    } else if idx % 2 == 0 {
                        (linear, linear)
                    } else {
                        (0.0, linear)
                    }
                } else {
                    let both = linear * 0.71;
                    (both, both)
                };
                let base = 0x47a0u16 + idx as u16;
                self.write_word(base, ucx::matrix_gain(left as f64))?;
                self.write_word(base + 0x40, ucx::matrix_gain(right as f64))?;
                self.playbacks[idx].fx_send_db = stored;
                Ok(())
            }
            ChannelId::Output(_) => Ok(()),
        }
    }

    fn set_stereo_split(&mut self, pb: usize, split: bool) -> Result<(), Error> {
        if pb >= self.playbacks.len() {
            return Err(Error::InvalidChannel(format!("playback {pb}")));
        }
        self.playbacks[pb].split = split;
        self.playbacks[pb ^ 1].split = split;
        Ok(())
    }

    fn set_width(&mut self, width: f32) -> Result<(), Error> {
        self.settings.width = width;
        for w in &mut self.playback_width {
            *w = (width * 100.0).round().clamp(-100.0, 100.0) as i16;
        }
        Ok(())
    }

    fn set_channel_width(&mut self, channel: ChannelId, width: f32) -> Result<(), Error> {
        let batch = self.begin_write_batch();
        let width = width.clamp(-1.0, 1.0);
        match channel {
            ChannelId::Input(idx) => {
                if idx >= self.inputs.len() {
                    return Err(Error::InvalidChannel(format!("input {idx}")));
                }
                let base = idx & !1;
                let other = base ^ 1;
                let linked = other < self.inputs.len() && self.input_pair_linked(base / 2);
                self.inputs[idx].width = width;
                if linked {
                    self.inputs[other].width = width;
                }
                for pair in 0..PAIRS {
                    self.clear_pair_overrides(ChannelId::Input(idx), pair);
                    if linked {
                        self.clear_pair_overrides(ChannelId::Input(other), pair);
                        self.write_input_pair(base, pair)?;
                    } else if other < self.inputs.len() {
                        self.write_input_send(idx, pair)?;
                    }
                }
            }
            ChannelId::Playback(idx) => {
                if idx >= self.playbacks.len() {
                    return Err(Error::InvalidChannel(format!("playback {idx}")));
                }
                let base = idx & !1;
                let other = base ^ 1;
                let linked = other < self.playbacks.len() && self.playback_linked(base / 2);
                self.playbacks[idx].width = width;
                if linked {
                    self.playbacks[other].width = width;
                }
                for pair in 0..PAIRS {
                    self.clear_pair_overrides(ChannelId::Playback(idx), pair);
                    if linked {
                        self.clear_pair_overrides(ChannelId::Playback(other), pair);
                        self.write_playback_pair(base, pair)?;
                    } else if other < self.playbacks.len() {
                        self.write_playback_send(idx, pair)?;
                    }
                }
            }
            ChannelId::Output(_) => {
                return Err(Error::InvalidChannel(
                    "width applies to inputs and playbacks".into(),
                ))
            }
        }
        finish_live_batch(batch, Ok(()))
    }

    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        if !self.is_uc() && (2..4).contains(&idx) {
            self.ucx_write_input_level(
                idx,
                InputLevel::from_code(raw).unwrap_or(InputLevel::Plus4dBu),
            )?;
        }
        if let Some(input) = self.inputs.get_mut(idx) {
            input.ref_level = raw;
            input.level = InputLevel::from_code(raw);
        }
        Ok(())
    }

    fn set_sensitivity(&mut self, idx: usize, sensitivity: Sensitivity) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "the UC has no software reference-level switch".into(),
            ));
        }
        let level = match sensitivity {
            Sensitivity::Minus10dBV => InputLevel::Minus10dBV,
            Sensitivity::Plus4dBu => InputLevel::Plus4dBu,
        };
        self.set_input_level(idx, level)
    }

    fn input_level_options(&self, idx: usize) -> Vec<(&'static str, u16)> {
        // The UCX Level register (`NN08`) carries the template
        // list on inputs 3/4; the UC has no software reference
        // level switch.
        if self.is_uc() || !(2..4).contains(&idx) {
            return Vec::new();
        }
        InputLevel::ALL
            .iter()
            .map(|level| (level.label(), level.code()))
            .collect()
    }

    fn set_input_level(&mut self, idx: usize, level: InputLevel) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "the UC has no software reference-level switch".into(),
            ));
        }
        // Measured on the UCX: Level is `NN08` on inputs 3/4.  The manual
        // also gives Level on 5–8, but that register was not captured.
        if !(2..4).contains(&idx) {
            return Err(Error::InvalidChannel(format!(
                "input {idx} has no measured Level control on the UCX"
            )));
        }
        self.ucx_write_input_level(idx, level)?;
        if let Some(input) = self.inputs.get_mut(idx) {
            input.level = Some(level);
            input.ref_level = level.code();
        }
        Ok(())
    }

    fn set_autoset(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "AutoSet is not decoded on the UC".into(),
            ));
        }
        if idx >= 2 {
            return Err(Error::InvalidChannel(format!(
                "input {idx} has no AutoSet on the UCX"
            )));
        }
        self.ucx_write_autoset(idx, on)?;
        if let Some(input) = self.inputs.get_mut(idx) {
            input.autoset = on;
        }
        Ok(())
    }

    fn set_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Dynamics do not exist on the UC".into(),
            ));
        }
        self.ucx_write_dynamics(channel, dynamics)?;
        match channel {
            ChannelId::Input(idx) => {
                if let Some(input) = self.inputs.get_mut(idx) {
                    input.dynamics = Some(dynamics.clamped());
                }
            }
            ChannelId::Output(idx) => {
                if let Some(output) = self.outputs.get_mut(idx) {
                    output.dynamics = Some(dynamics.clamped());
                }
            }
            ChannelId::Playback(_) => {}
        }
        Ok(())
    }

    fn set_reverb(&mut self, reverb: &Reverb) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Reverb does not exist on the UC".into(),
            ));
        }
        self.ucx_write_reverb(reverb)?;
        self.settings.reverb = Some(*reverb);
        Ok(())
    }

    fn set_echo(&mut self, echo: &Echo) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "Echo does not exist on the UC".into(),
            ));
        }
        self.ucx_write_echo(echo)?;
        self.settings.echo = Some(*echo);
        Ok(())
    }

    fn set_fx_return(&mut self, output: usize, db: f32) -> Result<(), Error> {
        if self.is_uc() {
            return Err(Error::InvalidChannel(
                "FX Return does not exist on the UC".into(),
            ));
        }
        if output >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output {output}")));
        }
        // The FX return fader tops out at 0 dB on the unit.  Positive
        // values are ignored by the device, so keep the model and the
        // write inside the readable range.
        let db = db.clamp(-65.0, 0.0);
        let pair = output / 2;
        if self.output_linked(pair) {
            let left = pair * 2;
            let right = left + 1;
            self.ucx_write_fx_return(left, db)?;
            self.ucx_write_fx_return(right, db)?;
            self.outputs[left].fx_return_db = db;
            self.outputs[right].fx_return_db = db;
        } else {
            self.ucx_write_fx_return(output, db)?;
            self.outputs[output].fx_return_db = db;
        }
        self.couple_speaker_b_fx(output, db)?;
        Ok(())
    }

    fn set_eq_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx} has no EQ")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.enabled = on;
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_band_type(
        &mut self,
        idx: usize,
        band: usize,
        band_type: EqBandType,
    ) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() || band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ input {idx} band {band}")));
        }
        if !EqBandType::for_band(band).contains(&band_type) {
            return Err(Error::InvalidChannel(format!(
                "EQ input {idx} band {} has no {band_type} type",
                band + 1
            )));
        }
        let Some(eq) = self.inputs[idx].eq.as_mut() else {
            return Err(Error::InvalidChannel(format!("input {idx} has no EQ")));
        };
        eq.bands[band].band_type = band_type;
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_band_freq(&mut self, idx: usize, band: usize, freq_hz: u16) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() || band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ input {idx} band {band}")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.bands[band].freq_hz = freq_hz.clamp(20, 20000);
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_band_q(&mut self, idx: usize, band: usize, q: f32) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() || band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ input {idx} band {band}")));
        }
        let q_limits = crate::presets::eq_q_range(self.reverb_product_and_version());
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.bands[band].q = q.clamp(q_limits.0, q_limits.1);
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_band_gain(&mut self, idx: usize, band: usize, gain_db: f32) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() || band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ input {idx} band {band}")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.bands[band].gain_db = gain_db.clamp(-20.0, 20.0);
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_low_cut_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx} has no low cut")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.low_cut_enabled = on;
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_low_cut_freq(&mut self, idx: usize, freq_hz: u16) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx} has no low cut")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.low_cut_freq_hz = freq_hz.clamp(20, 500);
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_eq_low_cut_slope(&mut self, idx: usize, slope_db_oct: u8) -> Result<(), Error> {
        if self.is_uc() || idx >= self.inputs.len() {
            return Err(Error::InvalidChannel(format!("input {idx} has no low cut")));
        }
        if let Some(eq) = self.inputs[idx].eq.as_mut() {
            eq.low_cut_slope_db_oct = slope_db_oct.clamp(6, 24);
        }
        self.sync_input_eq(idx);
        let s = self.input_settings[idx];
        self.ucx_write_channel_settings(idx, false, &s)
    }

    fn set_output_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        if self.is_uc() || idx >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output {idx} has no EQ")));
        }
        self.outputs[idx].eq = Some(*eq);
        self.sync_output_eq(idx);
        let s = self.output_settings[idx];
        self.ucx_write_channel_settings(idx, true, &s)
    }

    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        log::info!("Fireface set_clock_source: {source}");
        // The profile owns the offered names; the maps below only
        // encode them. A name outside the profile's list is rejected
        // even where an encoding exists (the UC's LTC on a UCX).
        if !self.settings.clock_sources.is_empty()
            && !self.settings.clock_sources.iter().any(|s| s == source)
        {
            return Err(Error::InvalidChannel(format!(
                "clock source {source} does not exist on this unit"
            )));
        }
        let index = match source {
            "Internal" => 0,
            "SPDIF Coaxial" | "SPDIF" => 1,
            "Optical" | "ADAT" => 2,
            "Word Clock" => 3,
            "LTC" => 4,
            _ => return Err(Error::InvalidChannel(format!("clock source {source}"))),
        };
        if self.is_uc() {
            self.settings.clock_source = source.to_string();
            self.uc_write_options()?;
        } else {
            // The UCX clock field is two bits (mask 0x0006).  Index 4 is
            // the UC's LTC source and does not exist on this unit.
            if index > 3 {
                return Err(Error::InvalidChannel(format!(
                    "clock source {source} does not exist on the UCX"
                )));
            }
            self.ucx_write_clock(index)?;
            self.settings.clock_source = source.to_string();
        }
        Ok(())
    }

    fn readable_device_settings(&mut self) -> Result<Option<ReadableState>, Error> {
        if !self.is_uc() {
            return Ok(None);
        }
        self.refresh_uc_device_settings().map(Some)
    }

    fn capture_scene(&self) -> Scene {
        let mut settings = self.settings.clone();
        settings.dim = self.settings.dim;
        settings.dim_saved = self.dim_saved.clone();
        // External Input and PFL are runtime monitor routes; their saved
        // routing state is restored from the model when they are re-engaged.
        settings.external_input = false;
        Scene {
            name: "Auto".into(),
            model: self.canonical_model().to_string(),
            matrix_overrides: self
                .matrix_overrides
                .iter()
                .map(|(&(source, block), &gain)| MatrixOverride {
                    source,
                    block,
                    gain,
                })
                .collect(),
            inputs: self.inputs.clone(),
            playbacks: self.playbacks.clone(),
            outputs: self.outputs.clone(),
            settings,
            main_sends: Vec::new(),
        }
    }

    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error> {
        // The UCX scene is thousands of register words.  Queue them and
        // send 63-word bursts with the device's drain gap; sending each
        // word separately made a connect take several seconds.
        let started = Instant::now();
        let batch = self.begin_write_batch();
        if !self.dry_run && self.cue_state.is_some() {
            self.release_cue()?;
        }
        let normalized = if self.model == Model::Ucx {
            let mut scene = scene.clone();
            scene.normalize_linked_pairs();
            Some(scene)
        } else {
            None
        };
        let scene = normalized.as_ref().unwrap_or(scene);
        scene.check_compatible(self.canonical_model())?;
        if scene.inputs.len() != self.inputs.len()
            || scene.playbacks.len() != self.playbacks.len()
            || scene.outputs.len() != self.outputs.len()
        {
            return Err(Error::InvalidChannel(
                "scene channel count does not match this device".into(),
            ));
        }
        // The device-owned group (preamp gain, phantom/PAD/Inst, reference
        // levels, clock/rate/optical) is not part of the connect write.
        // The UC reads it at connect, so its live values win over a stale
        // scene.  On the UCX, gain is read from the 0x8d stream; the
        // switches, references and options have no readback, so the scene
        // keeps their last written values.  Only the mixer group is applied.
        let device_inputs: Vec<_> = self
            .inputs
            .iter()
            .map(|i| {
                (
                    i.phantom,
                    i.pad,
                    i.instrument,
                    i.gain_max,
                    i.has_pad,
                    i.has_instrument,
                    i.ref_level,
                    i.autoset,
                )
            })
            .collect();
        // Input gain has no on-demand read.  Keep a front-panel value if
        // one was queued; otherwise leave the scene's last known value in
        // place for display (it is never written at connect).
        let known_gains = self.device_input_gain.clone();
        let device_clock = self.settings.clock_source.clone();
        let device_clock_sources = self.settings.clock_sources.clone();
        let device_optical = self.settings.optical_out_spdif;
        let device_spdif_pro = self.settings.spdif_professional;
        let device_line_in = self.settings.line_in_ref;
        let device_line_out = self.settings.line_out_ref;
        let device_phones = self.settings.phones_ref;
        let device_wc_single = self.settings.word_clock_single_speed;
        let device_wc_term = self.settings.word_clock_termination;
        let device_standalone = self.settings.standalone_midi;
        let device_eq_for_record = self.settings.eq_for_record;
        let device_reverb = self.settings.reverb;
        let device_echo = self.settings.echo;
        // The sample rate is device-owned: a scene does not move the clock.
        let live_sample_rate = self.settings.sample_rate;

        // Keep the live topology authoritative.  Older scene files can
        // carry a different row order (notably the UCX software-playback
        // row); map their values into the current channel order by name,
        // then restore the current names and IDs below.
        let current_input_names: Vec<String> = self.inputs.iter().map(|c| c.name.clone()).collect();
        let current_playback_names: Vec<String> =
            self.playbacks.iter().map(|c| c.name.clone()).collect();
        let current_output_names: Vec<String> =
            self.outputs.iter().map(|c| c.name.clone()).collect();
        let scene_input_names: Vec<String> = scene.inputs.iter().map(|c| c.name.clone()).collect();
        let scene_playback_names: Vec<String> =
            scene.playbacks.iter().map(|c| c.name.clone()).collect();
        let scene_output_names: Vec<String> =
            scene.outputs.iter().map(|c| c.name.clone()).collect();
        let input_order = scene_order_by_name(&current_input_names, &scene_input_names);
        let playback_order = scene_order_by_name(&current_playback_names, &scene_playback_names);
        let output_order = scene_order_by_name(&current_output_names, &scene_output_names);
        let current_inputs = self.inputs.clone();
        let current_playbacks = self.playbacks.clone();
        let current_outputs = self.outputs.clone();

        self.inputs = input_order
            .iter()
            .filter_map(|&idx| scene.inputs.get(idx).cloned())
            .collect();
        self.playbacks = playback_order
            .iter()
            .filter_map(|&idx| scene.playbacks.get(idx).cloned())
            .collect();
        self.outputs = output_order
            .iter()
            .filter_map(|&idx| scene.outputs.get(idx).cloned())
            .collect();
        for (current, saved) in current_inputs.iter().zip(self.inputs.iter_mut()) {
            saved.id = current.id;
            saved.name = current.name.clone();
            saved.channel_type = current.channel_type;
            saved.has_pad = current.has_pad;
            saved.has_instrument = current.has_instrument;
            saved.gain_max = current.gain_max;
            saved.sensitivity = current.sensitivity;
            // Older scenes predate input EQ persistence and deserialize
            // `eq` as None.  Do not let that erase the profile's EQ
            // topology: the EQ/phase controls disappear and the EQ
            // setters become no-ops.  Keep the live topology and apply
            // its default (flat/off) state until a scene carries EQ.
            if saved.eq.is_none() {
                saved.eq = current.eq.clone();
            }
            if saved.dynamics.is_none() {
                saved.dynamics = current.dynamics;
            }
        }
        for (current, saved) in current_playbacks.iter().zip(self.playbacks.iter_mut()) {
            saved.id = current.id;
            saved.name = current.name.clone();
        }
        for (current, saved) in current_outputs.iter().zip(self.outputs.iter_mut()) {
            saved.id = current.id;
            saved.name = current.name.clone();
            // Same legacy-scene rule as inputs: keep the live topology
            // when the saved output predates EQ persistence.
            if saved.eq.is_none() {
                saved.eq = current.eq;
            }
            if saved.dynamics.is_none() {
                saved.dynamics = current.dynamics;
            }
        }
        // The Control Room assignments are application configuration, not
        // mixer scene values.  Keep the live assignment when a scene is
        // recalled or reapplied so Dim and Recall keep addressing the pair
        // the user assigned.
        let live_main_out = self.settings.main_out;
        let live_main_b_out = self.settings.main_b_out;
        let live_speaker_b = self.settings.speaker_b;
        self.settings = scene.settings.clone();
        self.settings.sample_rate = live_sample_rate;
        self.settings.main_out = live_main_out;
        self.settings.main_b_out = live_main_b_out;
        // A linked pair is one control: the left side is authoritative for
        // the host-side flags and for loopback, as measured on TotalMix.
        for pair in 0..PAIRS {
            if self.output_linked(pair) {
                let left = pair * 2;
                let right = left + 1;
                self.outputs[right].loopback = self.outputs[left].loopback;
                self.outputs[right].talkback = self.outputs[left].talkback;
                self.outputs[right].no_trim = self.outputs[left].no_trim;
            }
        }
        self.matrix_overrides.clear();
        if self.is_uc() {
            for (idx, (input, saved)) in self.inputs.iter_mut().zip(device_inputs).enumerate() {
                if let Some(gain) = known_gains.get(&idx) {
                    input.gain = Some(*gain);
                }
                input.phantom = saved.0;
                input.pad = saved.1;
                input.instrument = saved.2;
                input.gain_max = saved.3;
                input.has_pad = saved.4;
                input.has_instrument = saved.5;
                input.ref_level = saved.6;
                input.level = InputLevel::from_code(saved.6);
                input.autoset = saved.7;
            }
        } else {
            // The UCX does not report input gain at connect, so the scene is
            // authoritative for the preamp group.  Live encoder moves still
            // update the model through the 0x8d stream.  Scenes written
            // before the half-dB model stored inputs 3/4 as whole dB with
            // `gain_max = 12`; convert those to raw half-dB units (0..24).
            for (idx, input) in self.inputs.iter_mut().enumerate() {
                if scene
                    .inputs
                    .get(idx)
                    .is_some_and(|saved| saved.gain_max == Some(12))
                    && input.gain_max == Some(24)
                {
                    input.gain = input.gain.map(|gain| (gain * 2).min(24));
                }
                if (2..4).contains(&idx) {
                    if input.level.is_none() {
                        input.level = InputLevel::from_code(input.ref_level);
                    }
                    if let Some(level) = input.level {
                        input.ref_level = level.code();
                    }
                }
            }
        }
        // Both the UC and the UCX read their options word at connect, so the
        // live values win over a scene that may predate a change made
        // elsewhere. The UCX read form (request 0x10 in) returns the options
        // under mask 0x05cf (measured on firmware 46); the bits above the
        // mask are undocumented status and are never written back.
        self.settings.clock_sources = device_clock_sources;
        if !self
            .settings
            .clock_sources
            .iter()
            .any(|source| *source == self.settings.clock_source)
        {
            // A scene written for the UC can carry LTC, which the UCX does
            // not offer.
            self.settings.clock_source = self
                .settings
                .clock_sources
                .first()
                .cloned()
                .unwrap_or_else(|| "Internal".into());
        }
        if self.is_uc() {
            self.settings.clock_source = device_clock.clone();
            self.settings.optical_out_spdif = device_optical;
            self.settings.spdif_professional = device_spdif_pro;
            self.settings.line_in_ref = device_line_in;
            self.settings.line_out_ref = device_line_out;
            self.settings.phones_ref = device_phones;
            self.settings.word_clock_single_speed = device_wc_single;
            self.settings.word_clock_termination = device_wc_term;
        }
        if self.model == Model::Ucx {
            // The UCX options word belongs to the unit, like the UC. Keep the
            // live options over a stale scene; the reference levels are
            // per-channel on the UCX and are not part of this word.
            self.settings.clock_source = device_clock.clone();
            self.settings.optical_out_spdif = device_optical;
            self.settings.spdif_professional = device_spdif_pro;
            self.settings.word_clock_single_speed = device_wc_single;
            self.settings.word_clock_termination = device_wc_term;
            self.settings.standalone_midi = device_standalone;
            self.settings.eq_for_record = device_eq_for_record;
        }
        if self.settings.reverb.is_none() {
            self.settings.reverb = device_reverb;
        }
        if self.settings.echo.is_none() {
            self.settings.echo = device_echo;
        }
        self.soloed.clear();
        self.muted.clear();
        self.cell_mutes.clear();
        self.mute_saved.clear();
        self.output_mute_saved.clear();

        // Seed mono matrix cells before the UC connect write.  On the UC
        // the full-matrix sequence is the only writer of those cells; the
        // other backends write each override explicitly below.
        for cell in &scene.matrix_overrides {
            if self.is_uc() && cell.block < BLOCKS {
                self.matrix_overrides
                    .insert((cell.source, cell.block), cell.gain.clamp(0.0, 1.0));
            }
        }

        if self.is_uc() {
            // Exact TotalMix app-level connect order: 0x15 bank reset,
            // then each output pair's 0x1a + 0x12 master + crosspoints,
            // Phones last.  This must happen before the meter tap opens
            // the PCM, because the UC latches routing at engine start.
            // The full matrix pass also writes the complete loopback bank
            // from the scene, so it must not be followed by per-pair
            // loopback writes.
            self.apply_uc_full_matrix()?;
        }
        for idx in 0..self.inputs.len() {
            if !self.is_uc() {
                // Phase is a register per side on the UCX.  Write both
                // values so a recall clears an inversion left on the unit.
                // The right-side register sits one channel block higher;
                // an unchanged write for the last input lands in the first
                // output block, so skip it when the dump already matches.
                let phase = self.inputs[idx].phase;
                if !self.skip_unchanged_output_state
                    || !self.ucx_input_word_matches_pre_connect(
                        idx,
                        ucx::offset::INPUT_PHASE,
                        phase as u16,
                    )
                {
                    self.set_phase(idx, phase)?;
                }
                let phase_r = self.inputs[idx].phase_r;
                let phase_r_reg =
                    ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_PHASE) + 0x100;
                if !self.skip_unchanged_output_state
                    || self.pre_connect_words.get(&phase_r_reg).copied() != Some(phase_r as u16)
                {
                    self.set_input_phase_right(idx, phase_r)?;
                }
                if idx < 4 {
                    if let Some(gain) = self.inputs[idx].gain_right {
                        self.set_input_gain_right(idx, gain)?;
                    }
                }
                // `ucx_write_input` rewrites both sides of a stereo pair
                // from either channel, so the odd channel would repeat the
                // same 9-pair row.  Its scene values are already in the
                // model; only the first side needs the device write.
                if idx < 4 || idx % 2 == 0 {
                    for p in 0..PAIRS {
                        let volume = self.inputs[idx].volumes[p];
                        self.apply_input_volume(idx, p, volume)?;
                    }
                }
                let linked = self.input_pair_linked(idx / 2);
                self.ucx_write_input_stereo(idx, linked)?;
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(idx), ucx::offset::MS_PROC),
                    self.inputs[idx].ms_proc as u16,
                )?;
                if idx < 2 {
                    self.ucx_write_autoset(idx, self.inputs[idx].autoset)?;
                }
            }
            self.set_mute(ChannelId::Input(idx), self.inputs[idx].mute)?;
            if !self.is_uc() {
                if self.inputs[idx].eq.is_some() {
                    self.sync_input_eq(idx);
                    if let Some(dynamics) = self.inputs[idx].dynamics {
                        self.ucx_update_dynamics_settings(ChannelId::Input(idx), &dynamics)?;
                    }
                    let s = self.input_settings[idx];
                    self.ucx_write_channel_settings(idx, false, &s)?;
                } else if let Some(dynamics) = self.inputs[idx].dynamics {
                    self.ucx_write_dynamics(ChannelId::Input(idx), &dynamics)?;
                }
            }
        }
        if !self.is_uc() {
            // Record enable is a device register on the UCX.  Write it after
            // the strip and DSP batches so no later word in the scene pass
            // can overwrite it.
            for idx in 0..self.inputs.len() {
                self.write_word(
                    ucx::channel_reg(ucx::input_channel(idx), ucx::offset::INPUT_RECORD),
                    self.inputs[idx].record as u16,
                )?;
            }
        }
        for idx in 0..self.playbacks.len() {
            if !self.is_uc() {
                for p in 0..PAIRS {
                    let volume = self.playbacks[idx].volumes[p];
                    self.apply_playback_volume(idx, p, volume)?;
                }
            }
            self.set_mute(ChannelId::Playback(idx), self.playbacks[idx].mute)?;
        }
        if !self.is_uc() {
            // FX sends are part of the per-channel scene.  They are separate
            // registers from the matrix and were previously left at the
            // unit's live value on recall.
            for idx in 0..self.inputs.len() {
                let fx = self.inputs[idx].fx_send_db;
                self.set_channel_fx_send(ChannelId::Input(idx), fx)?;
            }
            for idx in 0..self.playbacks.len() {
                let fx = self.playbacks[idx].fx_send_db;
                self.set_channel_fx_send(ChannelId::Playback(idx), fx)?;
            }
        }
        if !self.is_uc() {
            for cell in &scene.matrix_overrides {
                let Some(channel) = Self::matrix_source_channel(cell.source) else {
                    continue;
                };
                self.set_matrix_cell(channel, cell.block, cell.gain)?;
            }
            // Restore the scene's output levels as-is: the Speaker B fader
            // coupling must not re-gang Main and Speaker B while the saved
            // pair levels are written.
            self.speaker_b_coupling_suppressed = true;
            let restore_outputs = (|| -> Result<(), Error> {
                for idx in 0..self.outputs.len() {
                    let volume = self.outputs[idx].volume;
                    let mute = self.outputs[idx].mute;
                    // TotalMix's connect restore leaves an output level alone
                    // when the unit already holds it.  Rewriting that same
                    // value is what left the UCX right post-fader meter stale
                    // after a power cycle.  Mode words are still written.
                    if !self.skip_unchanged_output_state
                        || !self.ucx_output_volume_matches_pre_connect(idx, volume)
                    {
                        self.set_volume(ChannelId::Output(idx), 0, volume)?;
                    }
                    // Scene recall must also clear a mute left on the unit.
                    self.set_mute(ChannelId::Output(idx), mute)?;
                }
                Ok(())
            })();
            self.speaker_b_coupling_suppressed = false;
            restore_outputs?;
            // The output-mute enable leaf rides the scene recall: while
            // it is off the unit ignores the NN02 mute bits.
            self.write_word(ucx::global::MUTE_ENABLE, self.settings.output_mute_enable as u16)?;
            // Refresh the monitor flags too; this clears a stale Main Out
            // mute bit left by an earlier session.
            self.write_monitor_flags()?;
            // Balance and stereo mode are separate registers from volume.
            for pair in 0..PAIRS {
                let linked = self.output_linked(pair);
                let left = pair * 2;
                let right = left + 1;
                // TotalMix does not rewrite an unchanged stereo/mono mode
                // at connect.  A same-value write here is what leaves the
                // right post-fader meter stale on AN1/2 and AN3/4.
                if !self.skip_unchanged_output_state
                    || !self.ucx_output_stereo_matches_pre_connect(left, linked)
                {
                    self.ucx_write_output_stereo(left, linked)?;
                    self.ucx_write_output_stereo(right, linked)?;
                }
                if linked {
                    let balance = self.outputs[left].balance;
                    if !self.skip_unchanged_output_state
                        || !self.ucx_output_balance_matches_pre_connect(left, balance)
                    {
                        self.set_pan(ChannelId::Output(left), 0, balance)?;
                    }
                }
            }
            for pair in 0..PAIRS {
                if self.output_linked(pair) {
                    self.set_loopback(pair, self.outputs[pair * 2].loopback)?;
                } else {
                    for side in 0..2 {
                        let idx = pair * 2 + side;
                        self.set_loopback_channel(idx, self.outputs[idx].loopback)?;
                    }
                }
            }
            // Output phase is a per-side register pair.  Write both normal
            // and inverted values: a scene recall must clear a phase left
            // inverted on the unit, not only engage one.
            for idx in 0..self.outputs.len() {
                let inverted = if idx % 2 == 0 {
                    self.outputs[idx].phase_l
                } else {
                    self.outputs[idx].phase_r
                };
                if !self.skip_unchanged_output_state
                    || !self.ucx_output_word_matches_pre_connect(
                        idx,
                        ucx::offset::GAIN_REFLEVEL_OR_PHASE,
                        inverted as u16,
                    )
                {
                    self.set_output_phase(idx, inverted)?;
                }
            }
            for idx in 0..self.outputs.len() {
                if self.outputs[idx].eq.is_some() {
                    self.sync_output_eq(idx);
                    // `channel_settings` already includes the dynamics and
                    // Auto Level block; fold them in instead of writing
                    // those 12 registers a second time.
                    if let Some(dynamics) = self.outputs[idx].dynamics {
                        self.ucx_update_dynamics_settings(ChannelId::Output(idx), &dynamics)?;
                    }
                    let s = self.output_settings[idx];
                    self.ucx_write_channel_settings(idx, true, &s)?;
                } else if let Some(dynamics) = self.outputs[idx].dynamics {
                    self.ucx_write_dynamics(ChannelId::Output(idx), &dynamics)?;
                }
                let fx = self.outputs[idx].fx_return_db;
                let fx_word = (fx * 10.0).round() as i16 as u16;
                if !self.skip_unchanged_output_state
                    || !self.ucx_output_word_matches_pre_connect(
                        idx,
                        ucx::offset::FX_RETURN,
                        fx_word,
                    )
                {
                    // The scene restore writes the saved FX returns
                    // as-is, including an unequal Main/Speaker B pair;
                    // the partner copy must not homogenise it.
                    self.speaker_b_coupling_suppressed = true;
                    let result = self.set_fx_return(idx, fx);
                    self.speaker_b_coupling_suppressed = false;
                    result?;
                }
            }
            if let Some(reverb) = self.settings.reverb {
                self.ucx_write_reverb(&reverb)?;
            }
            if let Some(echo) = self.settings.echo {
                self.ucx_write_echo(&echo)?;
            }
            let scene_dim = self.settings.dim;
            let scene_speaker_b = self.settings.speaker_b;
            self.dim_saved = self.settings.dim_saved.clone();
            if !scene_dim {
                self.dim_saved.clear();
                self.settings.dim_saved.clear();
            }
            self.settings.dim = scene_dim;
            self.settings.external_input = false;
            self.external_input_saved = None;
            // The scene restores the PFL fields.  Listening starts from the
            // restored set; the cue target is not re-engaged by a scene load.
            self.pfl_active.clear();
            for (idx, input) in self.inputs.iter().enumerate() {
                if input.pfl {
                    self.pfl_active.insert(ChannelId::Input(idx));
                }
            }
            for (idx, playback) in self.playbacks.iter().enumerate() {
                if playback.pfl {
                    self.pfl_active.insert(ChannelId::Playback(idx));
                }
            }
            self.pfl_saved = None;
            self.cue_state = None;
            self.write_word(ucx::global::DIM, scene_dim as u16)?;
            self.set_mono(self.settings.mono)?;
            // The scene has just written its FX-return levels.  Force a
            // fresh Mute FX engagement if the scene requests it.
            let mute_fx = self.settings.mute_fx;
            self.settings.mute_fx = false;
            self.mute_fx_saved = None;
            self.set_mute_fx(mute_fx)?;
            if (scene_speaker_b || live_speaker_b)
                && self.settings.main_out.is_some()
                && self.settings.main_b_out.is_some()
            {
                self.set_speaker_b(scene_speaker_b)?;
            }
        }
        // Solo is part of the scene too.  Apply it after every send and
        // matrix write, because set_solo rewrites the sends of the other
        // channels; a scene with no solo channels leaves normal mode on.
        let soloed: Vec<ChannelId> = self
            .inputs
            .iter()
            .enumerate()
            .filter_map(|(idx, channel)| channel.solo.then_some(ChannelId::Input(idx)))
            .chain(
                self.playbacks
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, channel)| channel.solo.then_some(ChannelId::Playback(idx))),
            )
            .chain(
                self.outputs
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, channel)| channel.solo.then_some(ChannelId::Output(idx))),
            )
            .collect();
        for channel in soloed {
            self.set_solo(channel, true)?;
        }
        if !self.is_uc() {
            self.apply_ucx_preamp_state()?;
            self.apply_ucx_device_settings()?;
        }
        // The device clock is not part of the mixer scene write. The rate
        // family word is committed by the kernel at engine start (nothing
        // running); writing it here into a running stream moves the clock to
        // the model rate's family and drains the ring when that family differs
        // from the stream's. The scene's rate is adopted into the model above
        // (settings clone); the host moves the actual clock through the graph
        // force / re-prepare, never a raw family word into a live stream.
        let result = match batch {
            Some(batch) => batch.finish(),
            None => Ok(()),
        };
        // Pitch is a clock control owned by the host's rate-follow-mode
        // reconcile (nominal in PipeWire/Auto, the pro pitch in Device/IRQ,
        // written only after IRQ scheduling is confirmed). A scene apply must
        // not write it: a non-zero pitch into a timer-scheduled graph drains
        // the ring (the graph cannot track a pitched clock), and every reapply
        // would re-write the saved pitch. The scene's pitch is adopted into the
        // model above; the reconcile writes the mode-correct clock.
        if result.is_ok() {
            // Reconcile the Control Room monitor state with the live
            // assignment: a flag loaded against a not-yet-assigned pair is
            // cleared, and the monitor mutes follow the active assignment and
            // Speaker B state. The workspace restore re-applies the saved
            // flags afterwards, once the assignment is established.
            self.reconcile_control_room();
        }
        if result.is_ok() {
            if self.dry_run {
                log::info!(
                    "loaded the {} mixer scene model in {:?}",
                    self.model.name(),
                    started.elapsed()
                );
            } else {
                log::info!(
                    "applied the {} mixer scene in {:?}",
                    self.model.name(),
                    started.elapsed()
                );
            }
        }
        result
    }

    fn begin_connect_capture(&mut self) -> Result<bool, Error> {
        // The gate is the profile class's declared transfer plus the
        // transport's word capability — never a model name.
        if self.word_dump_spec().is_none() || self.info.caps & CAP_WORDS == 0 {
            return Ok(false);
        }
        self.begin_startup_state_dump()?;
        Ok(true)
    }

    fn connect_capture_pending(&self) -> bool {
        self.startup_dump_pending()
    }

    fn connect_capture_words(&self) -> std::collections::HashMap<u16, u16> {
        self.pre_connect_words().clone()
    }

    fn capture_outer_bound(&self) -> Option<std::time::Duration> {
        self.word_dump_spec().map(|spec| spec.capture_outer_bound())
    }

    fn wait_for_connect_capture(&mut self) -> Result<(), Error> {
        if !self.startup_dump_pending {
            return Ok(());
        }
        // Block on transport readiness for at most one heartbeat
        // cadence, so the heartbeat duty in `poll_events` keeps its
        // protocol cadence and a drained queue wakes us at once. The
        // cadence paces the loop; completion is decided by the dump
        // words, never by this wait expiring.
        let transport = self.transport();
        transport
            .wait(ucx::global::HEARTBEAT_INTERVAL)
            .map(|_| ())
    }

    fn poll_events(&mut self) -> Result<(), Error> {
        if self.startup_dump_pending && self.dump_words_complete(&self.state_words) {
            // The live stream continues past the dump (heartbeat echo,
            // status repeats), so a quiet window never opens. Repeated
            // addresses add no distinct word: two consecutive drained
            // batches without a new address mean the dump itself is in.
            // This is event-count stability, not a timed quiet window.
            if self.state_words.len() == self.startup_dump_last_len {
                self.startup_dump_stable_polls += 1;
            } else {
                self.startup_dump_stable_polls = 0;
                self.startup_dump_last_len = self.state_words.len();
            }
            if self.startup_dump_stable_polls >= 2 {
                self.finish_startup_dump();
            }
        }
        // The heartbeat is the word-dump classes' session duty: the
        // unit streams state (and the dump) only while it is refreshed.
        // Gated by the profile class's transfer, not by a model name.
        if self.word_dump_spec().is_some() && Instant::now() >= self.ucx_heartbeat_due {
            let sequence = self.ucx_heartbeat;
            if let Err(e) = self.write_word(ucx::global::HEARTBEAT, sequence) {
                log::warn!("state heartbeat failed: {e:?}");
            }
            self.ucx_heartbeat = (sequence + 1) & 0x0f;
            self.ucx_heartbeat_due = Instant::now() + ucx::global::HEARTBEAT_INTERVAL;
        }
        self.drain_events();
        Ok(())
    }

    fn meters(&self) -> Option<Vec<f32>> {
        match self.model {
            Model::Ucx => Some(
                (0..self.inputs.len())
                    .map(|i| self.meters.input(i))
                    .collect(),
            ),
            Model::Uc => Some(
                (0..self.inputs.len())
                    .map(|i| self.uc_meters.input(i))
                    .collect(),
            ),
        }
    }

    fn playback_meters(&self) -> Option<Vec<f32>> {
        Fireface::playback_meters(self)
    }

    fn output_meters(&self, post: bool) -> Option<Vec<f32>> {
        Fireface::output_meters(self, post)
    }

    fn input_meter_readings(&self) -> Option<Vec<MeterReading>> {
        // The UCX `meters()` is the power (RMS) word; the UC `meters()` is
        // the peak word, so the UC RMS comes from `input_rms_meters()`.
        let rms = self.input_rms_meters().or_else(|| self.meters())?;
        let peak = self.input_peaks()?;
        let over = self.input_ovr();
        Some(
            rms.iter()
                .zip(peak)
                .enumerate()
                .map(|(i, (rms, peak))| {
                    let over = over
                        .as_ref()
                        .and_then(|flags| flags.get(i).copied())
                        .unwrap_or(false);
                    (*rms, peak, over)
                })
                .collect(),
        )
    }

    fn input_meter_readings_post(&self) -> Option<Vec<MeterReading>> {
        let rms = self.input_post_meters()?;
        let peak = self.input_post_peaks()?;
        let over = self.input_ovr();
        Some(
            rms.iter()
                .zip(peak)
                .enumerate()
                .map(|(i, (rms, peak))| {
                    let over = over
                        .as_ref()
                        .and_then(|flags| flags.get(i).copied())
                        .unwrap_or(false);
                    (*rms, peak, over)
                })
                .collect(),
        )
    }

    fn playback_meter_readings(&self) -> Option<Vec<MeterReading>> {
        let rms = Fireface::playback_meters(self)?;
        let peak = self.playback_peaks()?;
        // The device's own over gate (its consecutive-over count against
        // the default gate) when the backend carries an over feed; with
        // no feed this reports false and the caller's shared
        // peak-threshold law decides.
        let over = self
            .playback_over_runs()
            .map(|runs| runs.iter().map(|run| *run >= protocol::UC_OVR_RUN_GATE).collect::<Vec<_>>())
            .or_else(|| self.playback_ovr());
        Some(
            rms.into_iter()
                .zip(peak)
                .enumerate()
                .map(|(i, (rms, peak))| {
                    let over = over
                        .as_ref()
                        .and_then(|flags| flags.get(i).copied())
                        .unwrap_or(false);
                    (rms, peak, over)
                })
                .collect(),
        )
    }

    fn output_meter_readings(&self, post: bool) -> Option<Vec<MeterReading>> {
        let rms = Fireface::output_meters(self, post)?;
        let peak = self.output_peaks(post)?;
        let over = self
            .output_over_runs()
            .map(|runs| runs.iter().map(|run| *run >= protocol::UC_OVR_RUN_GATE).collect::<Vec<_>>())
            .or_else(|| self.output_ovr());
        Some(
            rms.into_iter()
                .zip(peak)
                .enumerate()
                .map(|(i, (rms, peak))| {
                    let over = over
                        .as_ref()
                        .and_then(|flags| flags.get(i).copied())
                        .unwrap_or(false);
                    (rms, peak, over)
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::EqBand;
    use std::sync::Arc;

    #[test]
    fn db_to_linear_carries_the_minus_65_to_plus_6_law() {
        assert_eq!(db_to_linear(-65.0), 0.0);
        assert_eq!(db_to_linear(-300.0), 0.0);
        assert_eq!(db_to_linear(f32::NEG_INFINITY), 0.0);
        assert_eq!(db_to_linear(6.0), 2.0);
        assert_eq!(db_to_linear(12.0), 2.0);
        assert_eq!(db_to_linear(0.0), 1.0);
        assert!((db_to_linear(-20.0) - 0.1).abs() < 1e-6);
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Write {
        Vendor(u8, u16, u16),
        Words(Vec<(u16, u16)>),
    }

    struct MockTransport {
        info: DeviceInfo,
        writes: Arc<Mutex<Vec<Write>>>,
        levels: Arc<Mutex<u32>>,
        /// The `0x10` word a settings read returns; `None` answers empty,
        /// so the read at open leaves the defaults.
        settings: Arc<Mutex<Option<u32>>>,
        /// Artificial device pacing: every word burst sleeps this long.
        write_delay_ms: Arc<std::sync::atomic::AtomicU64>,
    }

    impl MockTransport {
        fn new(model: Model) -> (Self, Arc<Mutex<Vec<Write>>>) {
            let writes = Arc::new(Mutex::new(Vec::new()));
            let levels = Arc::new(Mutex::new(0x3480));
            let info = DeviceInfo {
                card: 0,
                model,
                personality: Personality::from_model(model, false)
                    .expect("mock model has a personality"),
                iso: false,
                caps: CAP_VENDOR | CAP_WORDS | CAP_METERS | CAP_STATUS | CAP_PCM,
                channels: 18,
                inputs: 18,
                outputs: 18,
                playback: 18,
                matrix_sources: 36,
                meter_bytes: 244,
                state_ep: 0x8d,
                meter_ep: 0x85,
                status_ep: 0x8b,
                rate: 48000,
                firmware: 1,
                name: model.name().into(),
                serial: "TEST".into(),
                abi: ABI_VERSION,
            };
            (
                Self {
                    info,
                    writes: Arc::clone(&writes),
                    levels,
                    settings: Arc::new(Mutex::new(None)),
                    write_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                },
                writes,
            )
        }
    }

    impl ControlTransport for MockTransport {
        fn info(&self) -> &DeviceInfo {
            &self.info
        }

        fn vendor(
            &self,
            request: u8,
            direction: Direction,
            value: u16,
            index: u16,
            _data: &[u8],
        ) -> Result<Vec<u8>, Error> {
            let ms = self
                .write_delay_ms
                .load(std::sync::atomic::Ordering::Relaxed);
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            self.writes
                .lock()
                .unwrap()
                .push(Write::Vendor(request, value, index));
            if request == protocol::req::LEVELS {
                if direction == Direction::In {
                    return Ok(self.levels.lock().unwrap().to_le_bytes().to_vec());
                }
                *self.levels.lock().unwrap() = value as u32;
            }
            if request == protocol::req::SETTINGS && direction == Direction::In {
                if let Some(word) = *self.settings.lock().unwrap() {
                    return Ok(word.to_le_bytes().to_vec());
                }
            }
            if request == protocol::req::SETTINGS && direction == Direction::Out {
                // Mirror the options word the way the unit does: index 1487
                // replaces the full word; any other index is the write mask.
                let mut word = self.settings.lock().unwrap();
                if index == 1487 {
                    *word = Some(value as u32);
                } else if index != 48 {
                    let current = word.unwrap_or(0);
                    *word = Some((current & !index as u32) | (value as u32 & index as u32));
                }
            }
            Ok(Vec::new())
        }

        fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
            let ms = self
                .write_delay_ms
                .load(std::sync::atomic::Ordering::Relaxed);
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            self.writes
                .lock()
                .unwrap()
                .push(Write::Words(words.to_vec()));
            Ok(())
        }

        fn wait(&self, _timeout: Duration) -> Result<bool, Error> {
            Ok(false)
        }

        fn read_event(&self) -> Result<Event, Error> {
            Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "no events").into())
        }

        fn is_connected(&self) -> bool {
            true
        }
    }

    /// All IF1 words written so far, flattened across batch boundaries.
    fn written_words(writes: &Arc<Mutex<Vec<Write>>>) -> Vec<(u16, u16)> {
        writes
            .lock()
            .unwrap()
            .iter()
            .filter_map(|w| match w {
                Write::Words(v) => Some(v.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn open(model: Model) -> (Fireface, Arc<Mutex<Vec<Write>>>) {
        let (t, writes) = MockTransport::new(model);
        let info = t.info.clone();
        (Fireface::from_transport(Box::new(t), info).unwrap(), writes)
    }

    fn open_async(model: Model) -> (Fireface, Arc<Mutex<Vec<Write>>>) {
        let (t, writes) = MockTransport::new(model);
        let info = t.info.clone();
        (
            Fireface::from_transport_with_writer(Box::new(t), info, true).unwrap(),
            writes,
        )
    }

    fn open_delayed(
        model: Model,
        delay_ms: u64,
        async_writer: bool,
    ) -> (Fireface, Arc<Mutex<Vec<Write>>>) {
        let (t, writes) = MockTransport::new(model);
        t.write_delay_ms
            .store(delay_ms, std::sync::atomic::Ordering::Relaxed);
        let info = t.info.clone();
        (
            Fireface::from_transport_with_writer(Box::new(t), info, async_writer).unwrap(),
            writes,
        )
    }

    /// Regression test for the control-I/O worker (H4): with a device
    /// that paces its word bursts and vendor requests, a live write on
    /// either model returns promptly because the worker owns the pacing.
    #[test]
    fn live_writes_return_before_the_device_pacing() {
        let (mut uc, _writes) = open_delayed(Model::Uc, 300, true);
        let t0 = std::time::Instant::now();
        uc.set_volume(ChannelId::Output(0), 0, 0.5).unwrap();
        assert!(
            t0.elapsed() < Duration::from_millis(100),
            "the UC write queued promptly"
        );

        let (mut ucx, _writes2) = open_delayed(Model::Ucx, 300, true);
        let t1 = std::time::Instant::now();
        ucx.set_volume(ChannelId::Output(0), 0, 0.5).unwrap();
        assert!(
            t1.elapsed() < Duration::from_millis(100),
            "the UCX write queued promptly"
        );
    }

    /// The engine-status rate and input-sync read decode one cached `0x11`
    /// status word. With a write burst queued (a scene load or an undo/redo
    /// replay) the read must serve the cached word promptly, not sleep behind
    /// the device's burst pacing while the backend lock is held.
    #[test]
    fn status_read_does_not_wait_behind_a_write_burst() {
        let (mut dev, _writes) = open_delayed(Model::Ucx, 200, true);
        // Warm the cache while the device is idle.
        let _ = dev.device_rate();
        // Queue a slowly-paced write, then read the status word.
        dev.set_volume(ChannelId::Output(0), 0, 0.9).unwrap();
        let t0 = std::time::Instant::now();
        let _ = dev.device_rate();
        let _ = dev.input_sync_status();
        assert!(
            t0.elapsed() < Duration::from_millis(100),
            "the status read waited behind the write burst: {:?}",
            t0.elapsed()
        );
    }

    /// The solo-clear path that a Reset Mix runs: many setters, each opening
    /// and closing one write batch. The producer must return at protocol
    /// speed while the device worker drains the coalesced state.
    #[test]
    fn a_solo_clear_returns_before_the_device_drain() {
        let (mut dev, writes) = open_delayed(Model::Ucx, 25, true);
        let pairs = dev.output_pair_count();

        let started = std::time::Instant::now();
        for index in 0..4 {
            dev.set_solo(ChannelId::Input(index), false).unwrap();
            for pair in 0..2.min(pairs) {
                dev.set_solo_at(ChannelId::Input(index), pair, false)
                    .unwrap();
            }
        }
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "the solo clear waited for the device: {:?}",
            started.elapsed()
        );

        // The served model stays readable while the worker is busy.
        let read = std::time::Instant::now();
        assert!(!dev.inputs().is_empty());
        assert!(
            read.elapsed() < Duration::from_millis(50),
            "the model read waited for the device"
        );

        dev.flush_writer().expect("drain the device writer");
        assert!(
            !written_words(&writes).is_empty(),
            "the coalesced writes reached the device"
        );
    }

    #[test]
    fn ucx_output_meters_are_mapped_to_internal_order() {
        let mut raw = vec![0.0f32; 18];
        raw[0] = 0.1; // AN1 L (display pair 0)
        raw[1] = 0.2;
        raw[6] = 0.3; // Phones L (display pair 3)
        raw[7] = 0.4;
        let out = reorder_output_meters(&raw, &[1, 2, 3, 0, 4, 5, 6, 7, 8]);
        assert_eq!(out[0], 0.3, "internal pair 0 is Phones");
        assert_eq!(out[1], 0.4);
        assert_eq!(out[2], 0.1, "internal pair 1 is AN1/2");
        assert_eq!(out[3], 0.2);
    }

    #[test]
    fn ucx_output_fader_and_mute_go_to_the_dsp_channel() {
        let (mut dev, writes) = open(Model::Ucx);
        // Output channel 2 = AN1 (pair 1, side 0) -> DSP output 0 -> 0x12.
        dev.set_volume(ChannelId::Output(2), 0, 0.5).unwrap();
        dev.set_mute(ChannelId::Output(2), true).unwrap();
        let w = writes.lock().unwrap();
        assert!(
            w.contains(&Write::Words(vec![(0x1200, 0xfd76)]))
                || w.iter()
                    .any(|x| matches!(x, Write::Words(v) if v[0].0 == 0x1200))
        );
        assert!(w
            .iter()
            .any(|x| matches!(x, Write::Words(v) if v[0] == (0x1202, 1))));
    }

    #[test]
    fn ucx_output_mute_writes_the_phones_mode_bit() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_mute(ChannelId::Output(0), true).unwrap();
        assert!(
            written_words(&writes).contains(&(0x1802, 1)),
            "Phones mute mode bit"
        );

        writes.lock().unwrap().clear();
        dev.set_mute(ChannelId::Output(0), false).unwrap();
        assert!(
            written_words(&writes).contains(&(0x1802, 0)),
            "Phones mute mode bit cleared"
        );
    }

    #[test]
    fn ucx_assigning_main_does_not_write_the_output_mode_bit() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_main_out(Some(1)).unwrap();
        let w = written_words(&writes);
        assert!(
            !w.iter().any(|(reg, _)| *reg == 0x1202 || *reg == 0x1302),
            "Main assignment must not touch the AN1/2 mode word"
        );
        assert!(w.contains(&(0x3f9e, 0)));
    }

    #[test]
    fn ucx_assigning_speaker_b_monitor_mutes_the_inactive_pair() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        writes.lock().unwrap().clear();
        dev.set_main_out_b(Some(0)).unwrap();
        let w = written_words(&writes);
        assert!(w.contains(&(0x1802, 2)));
        assert!(w.contains(&(0x1902, 2)));
        assert!(w.contains(&(0x3d00, 0)));
    }

    #[test]
    fn ucx_main_output_mute_sets_and_clears_the_monitor_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        writes.lock().unwrap().clear();

        dev.set_mute(ChannelId::Output(2), true).unwrap();
        let w = written_words(&writes);
        assert!(
            w.iter()
                .any(|(reg, value)| *reg == 0x1202 && value & 1 == 1),
            "Main mute mode bit"
        );
        assert!(w.contains(&(0x3f9e, 4)), "Main mute monitor flag");

        writes.lock().unwrap().clear();
        dev.set_mute(ChannelId::Output(2), false).unwrap();
        let w = written_words(&writes);
        assert!(
            w.iter()
                .any(|(reg, value)| *reg == 0x1202 && value & 1 == 0),
            "Main mute mode bit cleared"
        );
        assert!(w.contains(&(0x3f9e, 0)), "Main mute monitor flag cleared");
    }

    #[test]
    fn ucx_mono_preserves_the_main_output_mute_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_mute(ChannelId::Output(2), true).unwrap();
        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        assert!(written_words(&writes).contains(&(0x3f9e, 6)));
    }

    #[test]
    fn ucx_scene_apply_writes_matrix_before_output_modes() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        let scene = dev.capture_scene();
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let words = written_words(&writes);
        let matrix = words
            .iter()
            .position(|(addr, _)| (0x4000..0x5000).contains(addr))
            .expect("matrix write");
        let mode = words
            .iter()
            .position(|(addr, _)| *addr == 0x1202)
            .expect("output mode write");
        assert!(
            matrix < mode,
            "RME writes matrix/fader records before output mode words"
        );
    }

    fn seed_pre_connect_output_state(dev: &mut Fireface, scene: &Scene) {
        // Populate the cached EQ/dynamics settings the scene will use, so
        // the seeded words match what apply_scene generates.
        let _ = dev.load_scene_model(scene);
        for (idx, output) in scene.outputs.iter().enumerate() {
            let pair = idx / 2;
            let linked = scene
                .settings
                .output_link
                .get(pair)
                .copied()
                .unwrap_or(true);
            let words = [
                (
                    ucx::offset::MUTE_OR_FADER,
                    ucx::linear_to_tenths(output.volume.clamp(0.0, 2.0)),
                ),
                (ucx::offset::OUTPUT_STEREO, linked as u16),
                (
                    ucx::offset::FX_SEND_OR_BALANCE,
                    scene.outputs[pair * 2].balance as i16 as u16,
                ),
                (
                    ucx::offset::GAIN_REFLEVEL_OR_PHASE,
                    if idx % 2 == 0 {
                        output.phase_l
                    } else {
                        output.phase_r
                    } as u16,
                ),
                (
                    ucx::offset::FX_RETURN,
                    (output.fx_return_db * 10.0).round() as i16 as u16,
                ),
            ];
            for (offset, value) in words {
                if let Some(reg) = Fireface::ucx_output_reg(idx, offset) {
                    dev.pre_connect_words.insert(reg, value);
                }
            }
            for (offset, value) in dev.output_settings[idx].registers() {
                if let Some(reg) = Fireface::ucx_output_reg(idx, offset) {
                    dev.pre_connect_words.insert(reg, value);
                }
            }
            if pair <= 3 {
                let ref_code = if pair == 0 {
                    scene.settings.phones_ref
                } else {
                    scene.settings.line_out_ref
                };
                if let Some(reg) = Fireface::ucx_output_reg(idx, ucx::offset::OUTPUT_REF_LEVEL) {
                    dev.pre_connect_words.insert(reg, ref_code);
                }
            }
        }
    }

    #[test]
    fn the_startup_dump_establishes_the_link_precondition() {
        let (mut dev, _writes) = open(Model::Ucx);
        // A complete dump with the phones output split and the first input
        // pair split.  The model defaults are linked, so this must change.
        for word in 0..1501u16 {
            dev.pre_connect_words.insert(word, 1);
        }
        dev.pre_connect_words.insert(dev_profile_sentinel(&dev), 1);
        dev.pre_connect_words.insert(0x1804, 0); // phones output split
        dev.pre_connect_words.insert(0x0002, 0); // input 1/2 split
        dev.apply_ucx_dump_links();
        assert!(!dev.settings.output_link[0]);
        assert!(!dev.settings.input_pair_link[0]);
    }

    #[test]
    fn a_live_link_word_updates_the_model() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x1804, 0); // phones output split
        assert!(!dev.settings.output_link[0]);
        dev.apply_ucx_state_word(0x0002, 0); // input 1/2 split
        assert!(!dev.settings.input_pair_link[0]);
    }

    #[test]
    fn ucx_connect_restore_leaves_matching_output_volumes_untouched() {
        let (mut dev, writes) = open(Model::Ucx);
        let scene = dev.capture_scene();
        seed_pre_connect_output_state(&mut dev, &scene);
        writes.lock().unwrap().clear();

        dev.apply_scene_at_connect(&scene).unwrap();

        let words = written_words(&writes);
        for addr in [0x1200, 0x1300, 0x1400, 0x1500] {
            assert!(
                !words.iter().any(|(reg, _)| *reg == addr),
                "connect restore rewrote the unchanged output volume {addr:#06x}"
            );
        }
        assert!(
            words.iter().any(|(reg, _)| *reg == 0x1202),
            "connect restore must still write the output mode word"
        );
    }

    #[test]
    fn ucx_connect_restore_leaves_matching_output_state_untouched() {
        let (mut dev, writes) = open(Model::Ucx);
        let scene = dev.capture_scene();
        seed_pre_connect_output_state(&mut dev, &scene);
        writes.lock().unwrap().clear();

        dev.apply_scene_at_connect(&scene).unwrap();

        let words = written_words(&writes);
        for &(reg, value) in &words {
            let offset = (reg & 0xff) as u8;
            let scalar = [0, 1, 3, 4, 7, 8].contains(&offset);
            let settings = (0x20..=0x8f).contains(&offset);
            if (0x1200..=0x1bff).contains(&reg) && (scalar || settings) {
                panic!("connect restore rewrote unchanged output register {reg:#06x}={value:#06x}");
            }
        }
        assert!(
            words.iter().any(|(reg, _)| *reg == 0x1202),
            "connect restore must still write the output mode word"
        );
    }

    #[test]
    fn ucx_connect_restore_writes_a_changed_output_volume() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.outputs[2].volume = ucx::tenths_to_linear(0xff59);
        // The unit still holds a different raw value for Main/AN1.
        dev.pre_connect_words.insert(0x1200, 0xff38);
        writes.lock().unwrap().clear();

        dev.apply_scene_at_connect(&scene).unwrap();

        let words = written_words(&writes);
        assert!(
            words
                .iter()
                .any(|(reg, value)| *reg == 0x1200 && *value == 0xff59),
            "a changed output level must still be written at connect"
        );
    }

    #[test]
    fn ucx_scene_recall_still_writes_every_output_volume() {
        let (mut dev, writes) = open(Model::Ucx);
        let scene = dev.capture_scene();
        seed_pre_connect_output_state(&mut dev, &scene);
        writes.lock().unwrap().clear();

        dev.apply_scene(&scene).unwrap();

        let words = written_words(&writes);
        assert!(
            words.iter().any(|(reg, _)| *reg == 0x1200),
            "an explicit scene recall remains authoritative"
        );
    }

    #[test]
    fn ucx_connect_restore_still_skips_a_matching_output_eq() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut eq = InputEq::default();
        eq.enabled = true;
        eq.bands[1] = EqBand {
            band_type: EqBandType::Bell,
            freq_hz: 4_270,
            q: 2.5,
            gain_db: 11.6,
        };
        dev.set_output_eq(0, &eq).unwrap();
        let scene = dev.capture_scene();
        seed_pre_connect_output_state(&mut dev, &scene);
        writes.lock().unwrap().clear();

        dev.apply_scene_at_connect(&scene).unwrap();

        let words = written_words(&writes);
        for offset in [
            ucx::offset::EQ_ON,
            ucx::offset::EQ1_TYPE,
            0x42,
            0x43,
            0x44,
            0x45,
            0x46,
            0x47,
            0x48,
            0x49,
            0x4a,
            0x4b,
        ] {
            let reg = Fireface::ucx_output_reg(0, offset).unwrap();
            assert!(
                !words.iter().any(|(addr, _)| *addr == reg),
                "connect restore rewrote an unchanged EQ register {reg:#06x}"
            );
        }
    }

    #[test]
    fn ucx_scene_recall_rewrites_the_output_eq_after_a_rate_change() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut eq = InputEq::default();
        eq.enabled = true;
        eq.bands[1] = EqBand {
            band_type: EqBandType::Bell,
            freq_hz: 4_270,
            q: 2.5,
            gain_db: 11.6,
        };
        dev.set_output_eq(0, &eq).unwrap();
        let scene = dev.capture_scene();
        seed_pre_connect_output_state(&mut dev, &scene);
        writes.lock().unwrap().clear();

        // A runtime reapply must write the full output state: the device
        // may have reloaded its own effects or routing at the new rate, and
        // the startup dump no longer describes it.
        dev.apply_scene(&scene).unwrap();

        let words = written_words(&writes);
        for offset in [
            ucx::offset::EQ_ON,
            ucx::offset::EQ1_TYPE,
            0x42,
            0x43,
            0x44,
            0x45,
            0x46,
            0x47,
            0x48,
            0x49,
            0x4a,
            0x4b,
        ] {
            let reg = Fireface::ucx_output_reg(0, offset).unwrap();
            assert!(
                words.iter().any(|(addr, _)| *addr == reg),
                "runtime reapply must rewrite EQ register {reg:#06x}"
            );
        }
    }

    #[test]
    fn ucx_connect_enables_output_mute_and_clears_a_stale_main_mute_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        let scene = dev.capture_scene();
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let words = written_words(&writes);
        assert!(
            words.contains(&(ucx::global::MUTE_ENABLE, 1)),
            "TotalMix enables the output mute bits at connect"
        );
        assert!(
            words.contains(&(0x3f9e, 0)),
            "a stale Main Out mute flag must be cleared at connect"
        );
    }

    #[test]
    fn scene_channel_order_is_mapped_by_name_not_position() {
        // An older UCX scene had Phones first, then AN1/AN2.  The current
        // profile has AN1/AN2 first, so positional cloning would swap them.
        let current = vec![
            "PCM AN1".to_string(),
            "PCM AN2".to_string(),
            "PCM Phones 7".to_string(),
        ];
        let saved = vec![
            "PCM Phones 7".to_string(),
            "PCM AN1".to_string(),
            "PCM AN2".to_string(),
        ];
        assert_eq!(scene_order_by_name(&current, &saved), vec![1, 2, 0]);
    }

    #[test]
    fn ucx_meter_peaks_are_full_scale_amplitude() {
        let mut bank = MeterBank::default();
        let mut p = MeterPacket {
            kind: MeterKind::Playback,
            power: [0; 20],
            peak: [0; 18],
            fx_power: [0; 2],
            fx_peak: [0; 2],
        };
        // Peak full scale is 2^27; -20 dBFS is one tenth of it.
        p.peak[0] = (1 << 27) / 10;
        let a = (1u64 << 23) / 10;
        p.power[0] = 512 * a * a / 2;
        bank.apply(&p);
        assert!((bank.playback_peak(0) - 0.1).abs() < 0.002);
        // The power word stays the mean-square reading, below the peak.
        assert!(bank.playback(0) < bank.playback_peak(0));
    }

    #[test]
    fn ucx_poll_events_sends_the_if1_heartbeat() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.poll_events().unwrap();
        let w = writes.lock().unwrap();
        assert!(w
            .iter()
            .any(|x| matches!(x, Write::Words(v) if v == &vec![(0x3f00, 0)])));
    }

    #[test]
    fn ucx_front_panel_volume_updates_the_phones_fader() {
        let (mut dev, _writes) = open(Model::Ucx);
        // -33.0 dB, signed tenths, as captured from the physical Phones knob.
        dev.apply_ucx_state_word(0x1800, 0xfeb6);
        dev.apply_ucx_state_word(0x1900, 0xfeb6);
        let expected = ucx::tenths_to_linear(0xfeb6);
        assert!((dev.outputs()[0].volume - expected).abs() < 1e-5);
        assert!((dev.outputs()[1].volume - expected).abs() < 1e-5);
        assert!((dev.hardware_volume().unwrap() - expected).abs() < 1e-5);
    }

    #[test]
    fn simplearc_prog_press_toggles_speaker_b_on_rising_edge_only() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.main_out = Some(0);
        dev.settings.main_b_out = Some(1);
        // Bit 1 = Prog (index 0), Speaker B toggle.
        dev.apply_ucx_state_word(0x3f03, 0x0002);
        assert!(dev.settings.speaker_b);
        // Held: repeated samples dispatch nothing.
        dev.apply_ucx_state_word(0x3f03, 0x0002);
        assert!(dev.settings.speaker_b);
        // Release: a toggle does not act on the falling edge.
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        assert!(dev.settings.speaker_b);
        dev.apply_ucx_state_word(0x3f03, 0x0002);
        assert!(!dev.settings.speaker_b);
    }

    #[test]
    fn simplearc_mono_and_mute_main_toggle_on_rising_edge() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.main_out = Some(0);
        // Bit 3 = B (index 2), Mono toggle.
        dev.apply_ucx_state_word(0x3f03, 0x0008);
        assert!(dev.settings.mono);
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        assert!(dev.settings.mono);
        // Bit 4 = C (index 3), Mute Main toggle, both pair channels.
        dev.apply_ucx_state_word(0x3f03, 0x0010);
        assert!(dev.outputs()[0].mute);
        assert!(dev.outputs()[1].mute);
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        dev.apply_ucx_state_word(0x3f03, 0x0010);
        assert!(!dev.outputs()[0].mute);
        assert!(!dev.outputs()[1].mute);
    }

    #[test]
    fn simplearc_talkback_is_momentary_push() {
        let (mut dev, _writes) = open(Model::Ucx);
        // Bit 2 = A (index 1), Talkback mode Push: press on, release off.
        dev.apply_ucx_state_word(0x3f03, 0x0004);
        assert!(dev.talkback_active);
        dev.apply_ucx_state_word(0x3f03, 0x0004);
        assert!(dev.talkback_active);
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        assert!(!dev.talkback_active);
    }

    #[test]
    fn simplearc_cue_phones_selects_the_phones_pair_then_main() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.main_out = Some(1);
        // Stored Phones 1 assignment is a Remote channel value; channel
        // 6 is display pair 3, which the UCX order maps to pair 0.
        dev.settings.phones_out = Some(6);
        // Bit 5 = D (index 4), Cue Phones 1.
        dev.apply_ucx_state_word(0x3f03, 0x0020);
        assert_eq!(dev.settings.cue_target_pair, Some(0));
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        dev.apply_ucx_state_word(0x3f03, 0x0020);
        assert_eq!(dev.settings.cue_target_pair, Some(1));
    }

    #[test]
    fn simplearc_encoder_steps_main_volume_half_db_per_detent() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.main_out = Some(0);
        dev.outputs_mut()[0].volume = 1.0;
        dev.outputs_mut()[1].volume = 1.0;
        // Clockwise detent: byte 0xff, host delta +1.
        dev.apply_ucx_state_word(0x3f03, 0xff00);
        let up = 10f32.powf(0.5 / 20.0);
        assert!((dev.outputs()[0].volume - up).abs() < 1e-5);
        // Counter-clockwise detent returns to unity.
        dev.apply_ucx_state_word(0x3f03, 0x0100);
        assert!((dev.outputs()[0].volume - 1.0).abs() < 1e-5);
        // Baseline samples carry no delta and change nothing.
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        assert!((dev.outputs()[0].volume - 1.0).abs() < 1e-5);
    }

    #[test]
    fn simplearc_encoder_follows_the_speaker_b_pair_while_active() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.main_out = Some(0);
        dev.settings.main_b_out = Some(1);
        dev.settings.speaker_b = true;
        dev.outputs_mut()[2].volume = 1.0;
        dev.outputs_mut()[3].volume = 1.0;
        dev.apply_ucx_state_word(0x3f03, 0xff00);
        let up = 10f32.powf(0.5 / 20.0);
        assert!((dev.outputs()[2].volume - up).abs() < 1e-5);
    }

    #[test]
    fn simplearc_802_generation_variant_is_gated_out() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.profile = &crate::profiles::fireface_802::PROFILE;
        // Generation 0x14+ on product 10 takes the 0x3f06 branch; the
        // UCX key law must not run on its encoder-only 0x3f03 words.
        dev.state_words.insert(0x3f00, 0x1400);
        dev.apply_ucx_state_word(0x3f03, 0x0008);
        assert!(!dev.settings.mono);
        // Below that generation the UCX law applies.
        dev.state_words.insert(0x3f00, 0x1300);
        dev.apply_ucx_state_word(0x3f03, 0x0000);
        dev.apply_ucx_state_word(0x3f03, 0x0008);
        assert!(dev.settings.mono);
    }

    #[test]
    fn live_recall_level_word_adopts_the_device_recall_value() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.recall_db = -1.5;
        // 0xffa1 as signed tenths is -9.5 dB: the word the firmware
        // emitted for an ARC long-press store (store -15 -> -23,
        // host recall -1.5 shifted by the same -8 dB).
        dev.apply_ucx_state_word(0x3d04, 0xffa1);
        assert!((dev.settings.recall_db - -9.5).abs() < 1e-6);
    }

    #[test]
    fn forwarded_pc_mask_and_encoder_byte_run_on_the_802_variant() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.profile = &crate::profiles::fireface_802::PROFILE;
        dev.state_words.insert(0x3f00, 0x1400);
        dev.settings.main_out = Some(1);
        dev.outputs_mut()[2].volume = 1.0;
        dev.outputs_mut()[3].volume = 1.0;
        // 0x3f06 bit 8 = ARC key 9: Mono toggle (PC-bank default).
        dev.apply_ucx_state_word(0x3f06, 0x0100);
        assert!(dev.settings.mono);
        dev.apply_ucx_state_word(0x3f06, 0x0000);
        assert!(dev.settings.mono);
        // 0x3f06 bit 9 = ARC key 10: select Volume Phones 1 encoder.
        // Stored Phones 1 assignment channel 6; the resolved display
        // pair depends on the profile order, so assert on the move:
        // Main (pair 1) stays, the Phones 1 pair steps.
        dev.settings.phones_out = Some(6);
        for i in 0..dev.outputs().len() {
            dev.outputs_mut()[i].volume = 1.0;
        }
        dev.apply_ucx_state_word(0x3f06, 0x0200);
        // 0x3f03 encoder byte as-is: +1 detent steps Phones 1, not Main.
        dev.apply_ucx_state_word(0x3f03, 0x0100);
        let up = 10f32.powf(0.5 / 20.0);
        assert!((dev.outputs()[2].volume - 1.0).abs() < 1e-5);
        assert!(
            dev.outputs()
                .iter()
                .any(|o| (o.volume - up).abs() < 1e-5),
            "a Phones pair stepped up"
        );
    }

    #[test]
    fn ucx_state_volume_addresses_map_to_phones_first_outputs() {
        assert_eq!(ucx::output_index_from_state(0x1800), Some(0));
        assert_eq!(ucx::output_index_from_state(0x1900), Some(1));
        // Measured with the front encoder on L.5/L.6 (the AN5/6 pair).
        assert_eq!(ucx::output_index_from_state(0x1600), Some(6));
        assert_eq!(ucx::output_index_from_state(0x1700), Some(7));
        assert_eq!(ucx::output_index_from_state(0x1200), Some(2));
        assert_eq!(ucx::output_index_from_state(0x2300), Some(17));
        assert_eq!(ucx::output_index_from_state(0x1802), None);
    }

    #[test]
    fn ucx_input_matrix_and_fader_table() {
        let (mut dev, writes) = open(Model::Ucx);
        // Input 4 (AN5) into pair 1 (AN1/2, DSP outputs 0/1).  Seed the
        // right side so the linked-pair test starts from the old unity
        // default for its partner channel.
        dev.set_volume(ChannelId::Input(5), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(4), 1, 0.5).unwrap();
        let w = writes.lock().unwrap();
        let words: Vec<(u16, u16)> = w
            .iter()
            .filter_map(|x| match x {
                Write::Words(v) => Some(v.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        // Input 4 (AN5 L) -> DSP left (0), input 5 (AN5 R) -> DSP right (1).
        assert!(words.contains(&(0x4004, ucx::matrix_gain(0.5))));
        assert!(words.contains(&(0x4045, ucx::matrix_gain(1.0))));
        assert!(words.iter().any(|(a, _)| *a == 0x12e4));
        assert!(words.iter().any(|(a, _)| *a == 0x12e5));
        assert!(words.iter().any(|(a, _)| *a == 0x13e4));
        assert!(words.iter().any(|(a, _)| *a == 0x13e5));
    }

    #[test]
    fn ucx_output_eq_writes_output_channel_settings() {
        let (mut dev, writes) = open(Model::Ucx);
        assert!(dev.outputs()[2].eq.is_some());
        let mut eq = dev.outputs()[2].eq.unwrap();
        eq.bands[0].gain_db = 6.0;
        writes.lock().unwrap().clear();
        dev.set_output_eq(2, &eq).unwrap();
        assert_eq!(dev.outputs()[2].eq.unwrap().bands[0].gain_db, 6.0);
        assert_eq!(
            dev.capture_scene().outputs[2].eq.unwrap().bands[0].gain_db,
            6.0
        );
        let dsp = ucx::output_pair_dsp(1).unwrap();
        let addr = ucx::channel_reg(ucx::output_channel(dsp), ucx::offset::eq_band(0).0);
        let w = writes.lock().unwrap();
        assert!(
            w.iter()
                .any(|x| matches!(x, Write::Words(v) if v.contains(&(addr, 60)))),
            "output EQ gain register not written"
        );
    }

    #[test]
    fn ucx_low_cut_enable_writes_its_register() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_low_cut_enabled(0, true).unwrap();
        assert!(dev.inputs()[0].eq.unwrap().low_cut_enabled);
        let addr = ucx::channel_reg(ucx::input_channel(0), ucx::offset::LOW_CUT_ON);
        let w = writes.lock().unwrap();
        assert!(
            w.iter()
                .any(|x| matches!(x, Write::Words(v) if v.contains(&(addr, 1)))),
            "low-cut enable register not written"
        );
    }

    #[test]
    fn ucx_preamp_and_loopback() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_gain(0, 48).unwrap();
        dev.set_loopback(0, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w
            .iter()
            .any(|x| matches!(x, Write::Words(v) if v == &vec![(0x0007, 480)])));
        assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 6)));
        assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 7)));
    }

    #[test]
    fn ucx_measured_front_panel_controls_write_their_registers() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_phantom(0, true).unwrap();
        dev.set_phantom(1, true).unwrap();
        dev.set_input_level(2, InputLevel::LoGain).unwrap();
        dev.set_input_level(3, InputLevel::Minus10dBV).unwrap();
        dev.set_autoset(0, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x0008, 1)])));
        assert!(w.contains(&Write::Words(vec![(0x0108, 1)])));
        assert!(w.contains(&Write::Words(vec![(0x0208, 2)])));
        assert!(w.contains(&Write::Words(vec![(0x0308, 0)])));
        assert!(w.contains(&Write::Words(vec![(0x000a, 1)])));
    }

    #[test]
    fn ucx_dynamics_write_the_measured_block() {
        let (mut dev, writes) = open(Model::Ucx);
        let d = Dynamics {
            on: true,
            gain_db: 3.0,
            attack_ms: 20,
            release_ms: 500,
            comp_threshold_db: -25.5,
            comp_ratio: 2.5,
            exp_threshold_db: -60.5,
            exp_ratio: 4.0,
            auto_level: true,
            auto_max_gain_db: 12.0,
            auto_headroom_db: 9.0,
            auto_rise_s: 2.5,
        };
        writes.lock().unwrap().clear();
        dev.set_dynamics(ChannelId::Input(0), &d).unwrap();
        let w = writes.lock().unwrap();
        let words: Vec<(u16, u16)> = w
            .iter()
            .filter_map(|x| match x {
                Write::Words(v) => Some(v.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(words.contains(&(0x0060, 1)));
        assert!(words.contains(&(0x0061, 30)));
        // Raw milliseconds on the wire: no +1 transform.
        assert!(words.contains(&(0x0062, 20)));
        assert!(words.contains(&(0x0063, 500)));
        assert!(words.contains(&(0x0064, (-255i16) as u16)));
        assert!(words.contains(&(0x0065, 25)));
        assert!(words.contains(&(0x0066, (-605i16) as u16)));
        assert!(words.contains(&(0x0067, 40)));
        assert!(words.contains(&(0x0080, 1)));
        assert!(words.contains(&(0x0081, 120)));
        assert!(words.contains(&(0x0082, 90)));
        assert!(words.contains(&(0x0083, 25)));
        assert_eq!(dev.inputs()[0].dynamics, Some(d));
    }

    #[test]
    fn ucx_output_balance_state_word_updates_the_pair() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x1201, (-50i16) as u16);
        assert_eq!(dev.outputs()[2].balance, -50);
        assert_eq!(dev.outputs()[3].balance, -50);
        assert_eq!(dev.pan(ChannelId::Output(2), 0).unwrap(), -50);
    }

    #[test]
    fn ucx_output_balance_has_its_own_register() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_pan(ChannelId::Output(2), 0, -50).unwrap();
        let w = written_words(&writes);
        assert!(w.contains(&(0x1201, (-50i16) as u16)));
        assert!(w.contains(&(0x1301, (-50i16) as u16)));
        drop(w);
        assert_eq!(dev.outputs()[2].balance, -50);
        assert_eq!(dev.outputs()[3].balance, -50);
        assert_eq!(dev.pan(ChannelId::Output(2), 0).unwrap(), -50);
        // The pair's volume registers are untouched by a balance move.
        assert_eq!(dev.outputs()[2].volume, 1.0);
    }

    #[test]
    fn width_and_ms_coefficients_follow_the_tmfx_law() {
        let width = width_ms_coefficients(1.0, 1.0, 0.5, false);
        for (got, want) in width.iter().zip([0.75, 0.25, 0.25, 0.75]) {
            assert!((got - want).abs() < 1e-6, "{width:?}");
        }
        let mono = width_ms_coefficients(1.0, 1.0, 0.0, false);
        for (got, want) in mono.iter().zip([0.5, 0.5, 0.5, 0.5]) {
            assert!((got - want).abs() < 1e-6, "{mono:?}");
        }
        let swapped = width_ms_coefficients(1.0, 1.0, -1.0, false);
        for (got, want) in swapped.iter().zip([0.0, 1.0, 1.0, 0.0]) {
            assert!((got - want).abs() < 1e-6, "{swapped:?}");
        }
        let ms = width_ms_coefficients(1.0, 1.0, 0.5, true);
        for (got, want) in ms.iter().zip([0.5, 0.25, 0.5, -0.25]) {
            assert!((got - want).abs() < 1e-6, "{ms:?}");
        }
    }

    #[test]
    fn ucx_mono_input_uses_the_equal_power_pan_into_linked_and_split_outputs() {
        for output_linked in [true, false] {
            let (mut dev, writes) = open(Model::Ucx);
            dev.set_input_pair_linked(0, false).unwrap();
            dev.set_output_linked(1, output_linked).unwrap();
            dev.set_pan(ChannelId::Input(0), 1, 0).unwrap();
            writes.lock().unwrap().clear();
            dev.set_volume(ChannelId::Input(0), 1, 0.5).unwrap();
            let mixed = ucx::matrix_gain(0.5 * std::f32::consts::FRAC_1_SQRT_2 as f64);
            let w = written_words(&writes);
            assert!(w.contains(&(ucx::matrix_reg(0, Source::Input(0)), mixed)));
            assert!(w.contains(&(ucx::matrix_reg(1, Source::Input(0)), mixed)));

            writes.lock().unwrap().clear();
            dev.set_pan(ChannelId::Input(0), 1, -100).unwrap();
            if !output_linked {
                // A split cell pan writes no device word: the side is
                // the pan.  The stored pan reaches the matrix on the
                // next volume flush.
                let w = written_words(&writes);
                assert!(!w.iter().any(|(addr, _)| *addr == ucx::matrix_reg(0, Source::Input(0))));
                assert!(!w.iter().any(|(addr, _)| *addr == ucx::matrix_reg(1, Source::Input(0))));
                assert_eq!(dev.pan(ChannelId::Input(0), 1).unwrap(), -100);
                writes.lock().unwrap().clear();
                dev.set_volume(ChannelId::Input(0), 1, 0.5).unwrap();
            }
            let w = written_words(&writes);
            assert!(w.contains(&(ucx::matrix_reg(0, Source::Input(0)), ucx::matrix_gain(0.5))));
            assert!(w.contains(&(ucx::matrix_reg(1, Source::Input(0)), 0)));
        }
    }

    #[test]
    fn ucx_linked_input_balance_attenuates_only_its_own_side() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_output_linked(1, true).unwrap();
        dev.set_volume(ChannelId::Input(0), 1, 0.5).unwrap();
        dev.set_volume(ChannelId::Input(1), 1, 0.5).unwrap();
        dev.set_pan(ChannelId::Input(0), 1, -50).unwrap();
        // No clear: the pan and volume writes already sent these
        // words; the dirty flush suppresses unchanged cells.
        dev.set_volume(ChannelId::Input(0), 1, 0.5).unwrap();
        let w = written_words(&writes);
        assert!(w.contains(&(ucx::matrix_reg(0, Source::Input(0)), ucx::matrix_gain(0.5))));
        assert!(w.contains(&(
            ucx::matrix_reg(1, Source::Input(1)),
            ucx::matrix_gain(0.25)
        )));
        // The cross terms are written at zero gain: the full 2x2 is
        // owned by this write, so no stale cross term survives it.
        assert!(w.contains(&(ucx::matrix_reg(0, Source::Input(1)), ucx::matrix_gain(0.0))));
        assert!(w.contains(&(ucx::matrix_reg(1, Source::Input(0)), ucx::matrix_gain(0.0))));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 0), Some(0.5));
        assert_eq!(dev.matrix_cell(ChannelId::Input(1), 1), Some(0.25));
    }

    /// A Main pair coefficient into a linked destination expands to
    /// the full 2x2: diagonal at the coefficient, cross terms at zero.
    /// Writing the coefficient to all four cells sums both members
    /// into both ears (mono, louder) at every state load.
    #[test]
    fn a_linked_pair_coefficient_expands_to_the_full_matrix() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_playback_linked(0, true).unwrap();
        writes.lock().unwrap().clear();
        let blocks = dev.matrix_blocks_for_pair(0);
        dev.set_matrix_coefficient(ChannelId::Playback(0), blocks[0], 0.5)
            .unwrap();
        let w = written_words(&writes);
        let g = ucx::matrix_gain(0.5);
        let zero = ucx::matrix_gain(0.0);
        assert!(
            w.contains(&(ucx::matrix_reg(blocks[0] as u8, Source::Playback(0)), g)),
            "left diagonal carries the coefficient: {w:04x?}"
        );
        assert!(
            w.contains(&(ucx::matrix_reg(blocks[1] as u8, Source::Playback(1)), g)),
            "right diagonal carries the coefficient: {w:04x?}"
        );
        assert!(
            w.contains(&(ucx::matrix_reg(blocks[0] as u8, Source::Playback(1)), zero)),
            "left cross term is zero: {w:04x?}"
        );
        assert!(
            w.contains(&(ucx::matrix_reg(blocks[1] as u8, Source::Playback(0)), zero)),
            "right cross term is zero: {w:04x?}"
        );
    }

    #[test]
    fn ucx_solo_excluded_member_keeps_its_stored_fader_record() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_volume(ChannelId::Input(0), 0, 0.5).unwrap();
        dev.set_volume(ChannelId::Input(1), 0, 0.5).unwrap();
        // Another pair soloed into this submix silences input 1's send
        // at the matrix, but its stored fader record — mirrored by the
        // unit into the stand-alone input-mix record — must not move.
        dev.set_solo_at(ChannelId::Input(2), 0, true).unwrap();
        // No clear: solo-at already sent the zero matrix word; the
        // dirty flush suppresses it on this repeat write.
        dev.set_volume(ChannelId::Input(1), 0, 0.5).unwrap();
        let w = written_words(&writes);
        let right_dsp = ucx::output_pair_dsp(0).unwrap() + 1;
        let table = ucx::fader_table_reg(right_dsp as u8, 1);
        assert!(
            w.contains(&(table, ucx::fader_level(ucx::linear_to_tenths(0.5) as i16))),
            "fader record carries the stored level"
        );
        assert!(
            w.contains(&(ucx::matrix_reg(right_dsp as u8, Source::Input(1)), 0)),
            "matrix coefficient carries the solo-effective level"
        );
    }

    #[test]
    fn ucx_channel_width_rewrites_the_pair_matrix() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(1), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();
        dev.set_channel_width(ChannelId::Input(0), 0.0).unwrap();
        // At width 0 the pair is the half-sum: both sides are 0.5.
        let mixed = ucx::matrix_gain(0.5);
        {
            let w = written_words(&writes);
            // AN1/2 is pair 1: DSP outputs 0/1, sources 0/1.
            assert!(w.contains(&(0x4000, mixed)));
            assert!(w.contains(&(0x4001, mixed)));
            assert!(w.contains(&(0x4040, mixed)));
            assert!(w.contains(&(0x4041, mixed)));
        }
        assert_eq!(dev.inputs()[0].width, 0.0);
        assert_eq!(dev.inputs()[1].width, 0.0);

        // +1 restores the diagonals and clears the cross terms.
        writes.lock().unwrap().clear();
        dev.set_channel_width(ChannelId::Input(0), 1.0).unwrap();
        {
            let w = written_words(&writes);
            assert!(w.contains(&(0x4000, ucx::matrix_gain(1.0))));
            assert!(w.contains(&(0x4001, 0)));
            assert!(w.contains(&(0x4040, 0)));
        }

        // A routing with no live send is left alone.
        dev.set_volume(ChannelId::Input(0), 1, 0.0).unwrap();
        dev.set_volume(ChannelId::Input(1), 1, 0.0).unwrap();
        writes.lock().unwrap().clear();
        dev.set_channel_width(ChannelId::Input(0), 0.5).unwrap();
        let w = written_words(&writes);
        assert!(!w.iter().any(|(reg, _)| (0x4000..=0x4041).contains(reg)));
    }

    #[test]
    fn ucx_live_width_change_is_one_burst() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_volume(ChannelId::Input(4), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(5), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();
        dev.set_channel_width(ChannelId::Input(4), 0.0).unwrap();
        let w = writes.lock().unwrap();
        assert_eq!(w.len(), 1, "one USB burst for the whole width update");
        match &w[0] {
            Write::Words(words) => assert!(!words.is_empty()),
            other => panic!("expected IF1 words, got {other:?}"),
        }
    }

    /// A linked pair's straight cell write zeroes the cross terms: a
    /// diagonal-only write leaves the cross terms a previous width/MS
    /// state put on the unit (audible as mono into a stereo destination
    /// after a restart, until a width/MS touch rewrites the full pair).
    #[test]
    fn a_linked_pair_cell_write_zeroes_the_cross_terms() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Playback(0), 1, 1.0).unwrap();
        let w = written_words(&writes);
        let dsp = ucx::output_pair_dsp(1).unwrap() as u8;
        let zero = ucx::matrix_gain(0.0);
        assert!(
            w.iter()
                .any(|&(r, v)| r == ucx::matrix_reg(dsp, Source::Playback(1)) && v == zero),
            "playback partner cross term on the left row is zeroed: {w:04x?}"
        );
        assert!(
            w.iter().any(|&(r, _)| r == ucx::matrix_reg(dsp + 1, Source::Playback(1))),
            "playback partner row is written by the even member's write: {w:04x?}"
        );
        dev.set_input_pair_linked(0, true).unwrap();
        // No clear: the link transition already sent the zero cross
        // terms, and the dirty flush sends nothing for cells that
        // already hold the computed word (see the cross terms above).
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        let w = written_words(&writes);
        assert!(
            w.iter().any(|&(r, v)| r == ucx::matrix_reg(dsp, Source::Input(1)) && v == zero)
                && w.iter()
                    .any(|&(r, v)| r == ucx::matrix_reg(dsp + 1, Source::Input(0)) && v == zero),
            "input cross terms are zeroed: {w:04x?}"
        );
    }

    #[test]
    fn async_writer_flushes_live_words() {
        let (mut dev, writes) = open_async(Model::Ucx);
        dev.set_volume(ChannelId::Input(4), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(5), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();
        dev.set_channel_width(ChannelId::Input(4), 0.0).unwrap();
        dev.flush_writer().unwrap();
        let w = written_words(&writes);
        let mixed = ucx::matrix_gain(0.5);
        assert!(w.contains(&(ucx::matrix_reg(0, Source::Input(4)), mixed)));
    }

    #[test]
    fn iso_set_sample_rate_leaves_the_rate_sequence_to_the_driver() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.info.iso = true;
        writes.lock().unwrap().clear();

        dev.set_sample_rate(44_100).unwrap();

        assert_eq!(dev.settings().sample_rate, 44_100);
        assert!(!writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Vendor(protocol::req::SETTINGS, 0x0010, 48))));
    }

    #[test]
    fn async_writer_orders_words_before_vendor_requests() {
        let (mut dev, writes) = open_async(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_gain(0, 10).unwrap();
        dev.set_sample_rate(48_000).unwrap();
        dev.flush_writer().unwrap();
        let w = writes.lock().unwrap();
        let words = w
            .iter()
            .position(|x| matches!(x, Write::Words(_)))
            .expect("gain word");
        let vendor = w
            .iter()
            .position(|x| matches!(x, Write::Vendor(..)))
            .expect("rate vendor");
        assert!(
            words < vendor,
            "queued words must precede the vendor request"
        );
    }

    #[test]
    fn ucx_output_phase_writes_one_register_per_side() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        // AN 1/2 is internal pair 1, DSP channels 0x12/0x13.
        dev.set_output_phase(2, true).unwrap();
        dev.set_output_phase(3, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x1207, 1)])));
        assert!(w.contains(&Write::Words(vec![(0x1307, 1)])));
        drop(w);
        assert!(dev.outputs()[2].phase_l);
        assert!(dev.outputs()[3].phase_r);

        writes.lock().unwrap().clear();
        dev.set_output_phase(2, false).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x1207, 0)])));
        assert!(!dev.outputs()[2].phase_l);
    }

    #[test]
    fn ucx_no_trim_excludes_the_destination_from_trim() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_trim(ChannelId::Input(0), -6.0).unwrap();
        dev.set_pan(ChannelId::Input(0), 1, -100).unwrap();
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        let trimmed = ucx::matrix_gain(10f64.powf(-6.0 / 20.0));
        {
            let w = written_words(&writes);
            assert!(w.contains(&(0x4000, trimmed)));
        }

        writes.lock().unwrap().clear();
        dev.set_no_trim(2, true).unwrap();
        {
            let w = written_words(&writes);
            assert!(w.contains(&(0x4000, ucx::matrix_gain(1.0))));
        }
        assert!(dev.outputs()[2].no_trim);

        writes.lock().unwrap().clear();
        dev.set_no_trim(2, false).unwrap();
        {
            let w = written_words(&writes);
            assert!(w.contains(&(0x4000, trimmed)));
        }
        assert!(!dev.outputs()[2].no_trim);
    }

    #[test]
    fn ucx_loopback_is_per_side_when_split_and_left_wins_when_linked() {
        let (mut dev, writes) = open(Model::Ucx);
        // Internal pair 1 is AN 1/2, DSP outputs 0 and 1.
        dev.settings.output_link.resize(2, true);
        dev.settings.output_link[1] = false;

        writes.lock().unwrap().clear();
        dev.set_loopback_channel(2, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 0)));
        assert!(!w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 1)));
        drop(w);
        assert!(dev.outputs()[2].loopback);
        assert!(!dev.outputs()[3].loopback);

        writes.lock().unwrap().clear();
        dev.set_loopback_channel(3, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 1)));
        drop(w);
        assert!(dev.outputs()[2].loopback);
        assert!(dev.outputs()[3].loopback);

        // Linking copies the left side over the right.  Asking for the
        // right side to turn off while linked therefore leaves both on.
        dev.settings.output_link[1] = true;
        writes.lock().unwrap().clear();
        dev.set_loopback_channel(3, false).unwrap();
        assert!(dev.outputs()[2].loopback);
        assert!(dev.outputs()[3].loopback);

        // The reverse mismatch links to the left's off state.
        dev.settings.output_link[1] = false;
        dev.outputs[2].loopback = false;
        dev.outputs[3].loopback = true;
        writes.lock().unwrap().clear();
        dev.set_output_linked(1, true).unwrap();
        assert!(!dev.outputs()[2].loopback);
        assert!(!dev.outputs()[3].loopback);
    }

    #[test]
    fn ucx_talkback_receives_on_one_split_side_and_rebuilds_while_active() {
        let (mut dev, writes) = open(Model::Ucx);
        // Pair 1 is AN 1/2 (DSP 0/1); pair 2 is Main so Listenback can be
        // left out of the observation.
        dev.settings.output_link.resize(2, true);
        dev.settings.output_link[1] = false;
        dev.settings.main_out = None;
        for input in &mut dev.inputs {
            input.volumes.fill(0.0);
        }
        for playback in &mut dev.playbacks {
            playback.volumes.fill(0.0);
        }
        dev.inputs[0].volumes[1] = 1.0;
        dev.outputs[2].talkback = true;
        dev.outputs[3].talkback = false;
        let config = TalkbackConfig {
            source: Some(0),
            dim_db: -20.0,
            listenback: None,
            listenback_dim_db: -20.0,
        };

        writes.lock().unwrap().clear();
        dev.set_talkback_with(true, &config).unwrap();
        let words = written_words(&writes);
        assert!(words.iter().any(|(addr, _)| *addr == 0x12e0));
        assert!(words.iter().any(|(addr, _)| *addr == 0x4000));
        assert!(!words.iter().any(|(addr, _)| *addr == 0x13e0));

        // Turning the right receiver on while active adds only the right
        // side; the left route remains in the rebuilt activation.
        writes.lock().unwrap().clear();
        dev.set_talkback_receive(3, true).unwrap();
        let words = written_words(&writes);
        assert!(words.iter().any(|(addr, _)| *addr == 0x13e0));

        // Turning the left receiver off removes only that side.
        writes.lock().unwrap().clear();
        dev.set_talkback_receive(2, false).unwrap();
        assert!(!dev.outputs()[2].talkback);
        assert!(dev.outputs()[3].talkback);
        let words = written_words(&writes);
        assert!(words.iter().any(|(addr, _)| *addr == 0x13e0));
    }

    #[test]
    fn ucx_no_trim_uses_the_left_side_when_a_split_pair_is_linked() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.output_link.resize(2, true);
        dev.settings.output_link[1] = false;
        dev.set_no_trim(2, true).unwrap();
        dev.set_no_trim(3, false).unwrap();
        dev.set_output_linked(1, true).unwrap();
        assert!(dev.outputs()[2].no_trim);
        assert!(dev.outputs()[3].no_trim);

        dev.settings.output_link[1] = false;
        dev.set_no_trim(2, false).unwrap();
        dev.set_no_trim(3, true).unwrap();
        dev.set_output_linked(1, true).unwrap();
        assert!(!dev.outputs()[2].no_trim);
        assert!(!dev.outputs()[3].no_trim);
    }

    #[test]
    fn ucx_scene_restores_split_loopback_per_side() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.settings.output_link.resize(2, true);
        dev.settings.output_link[1] = false;
        let mut scene = dev.capture_scene();
        scene.outputs[2].loopback = true;
        scene.outputs[3].loopback = false;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 0)));
        assert!(!w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 1)));
    }

    #[test]
    fn ucx_scene_round_trips_split_output_host_flags() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.output_link.resize(2, true);
        dev.settings.output_link[1] = false;
        dev.outputs[2].loopback = true;
        dev.outputs[2].talkback = true;
        dev.outputs[2].no_trim = true;
        dev.outputs[3].loopback = false;
        dev.outputs[3].talkback = false;
        dev.outputs[3].no_trim = false;
        let scene = dev.capture_scene();

        let (mut restored, _writes) = open(Model::Ucx);
        restored.apply_scene(&scene).unwrap();
        assert!(restored.outputs()[2].loopback);
        assert!(restored.outputs()[2].talkback);
        assert!(restored.outputs()[2].no_trim);
        assert!(!restored.outputs()[3].loopback);
        assert!(!restored.outputs()[3].talkback);
        assert!(!restored.outputs()[3].no_trim);
    }

    #[test]
    fn ucx_control_room_speaker_b_and_dim_write_registers() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        writes.lock().unwrap().clear();
        dev.set_speaker_b(true).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.contains(&Write::Words(vec![(0x1202, 2)])));
            assert!(w.contains(&Write::Words(vec![(0x1302, 2)])));
            assert!(w.contains(&Write::Words(vec![(0x1402, 0)])));
            assert!(w.contains(&Write::Words(vec![(0x1502, 0)])));
            assert!(w.contains(&Write::Words(vec![(0x3d00, 1)])));
        }
        assert!(dev.settings().speaker_b);

        writes.lock().unwrap().clear();
        dev.set_speaker_b(false).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.contains(&Write::Words(vec![(0x1202, 0)])));
            assert!(w.contains(&Write::Words(vec![(0x1302, 0)])));
            assert!(w.contains(&Write::Words(vec![(0x1402, 2)])));
            assert!(w.contains(&Write::Words(vec![(0x1502, 2)])));
            assert!(w.contains(&Write::Words(vec![(0x3d00, 0)])));
        }
        assert!(!dev.settings().speaker_b);

        dev.set_main_out(Some(3)).unwrap();
        let before = (dev.outputs()[6].volume, dev.outputs()[7].volume);
        let untouched = (dev.outputs()[0].volume, dev.outputs()[1].volume);
        writes.lock().unwrap().clear();
        dev.set_dim_with(true, -30.0).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x3d03, 1)])));
        assert!(dev.settings().dim);
        assert!(dev.outputs()[6].volume < before.0);
        assert!(dev.outputs()[7].volume < before.1);
        assert!((dev.outputs()[0].volume - untouched.0).abs() < 1e-6);
        assert!((dev.outputs()[1].volume - untouched.1).abs() < 1e-6);

        writes.lock().unwrap().clear();
        dev.set_dim(false).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x3d03, 0)])));
        assert!((dev.outputs()[6].volume - before.0).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - before.1).abs() < 1e-6);
        assert!(!dev.settings().dim);
    }

    #[test]
    fn ucx_active_pair_word_names_the_active_monitor_pair() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(2)).unwrap();      // AN 3/4, DSP pair 1
        dev.set_main_out_b(Some(6)).unwrap();    // B pair index 6
        writes.lock().unwrap().clear();

        dev.set_speaker_b(true).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x3d00, 6)])));

        writes.lock().unwrap().clear();
        dev.set_speaker_b(false).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x3d00, 1)])));
    }

    #[test]
    fn ucx_main_out_change_writes_the_active_pair_word() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_speaker_b(false).unwrap();
        writes.lock().unwrap().clear();

        // AN 3/4 is DSP pair 1; with Speaker B off it is the active pair.
        dev.set_main_out(Some(2)).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x3d00, 1)])));
    }

    #[test]
    fn ucx_state_word_seeds_the_main_pair_only() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x3d00, 6);
        assert_eq!(dev.settings().main_out, Some(6));
        assert!(!dev.settings().speaker_b);
        assert_eq!(dev.settings().main_b_out, None);
        dev.apply_ucx_state_word(0x3d00, 0);
        assert_eq!(dev.settings().main_out, Some(1));
        assert!(!dev.settings().speaker_b);
    }

    #[test]
    fn ucx_startup_dump_seeds_the_main_pair_only() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.startup_dump_pending = true;
        dev.apply_ucx_state_word(0x3d00, 3);
        assert_eq!(
            dev.settings().main_out,
            Some(0),
            "the pre-connect dump must expose the Main pair set elsewhere"
        );
        assert!(!dev.settings().speaker_b);
        dev.apply_ucx_state_word(0x3d00, 1);
        assert_eq!(dev.settings().main_out, Some(2));
        assert!(!dev.settings().speaker_b);
    }

    #[test]
    fn ucx_dim_affects_main_and_linked_speaker_b_but_not_phones() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        let phones = (dev.outputs()[0].volume, dev.outputs()[1].volume);
        let main_before = (dev.outputs()[2].volume, dev.outputs()[3].volume);
        let b_before = (dev.outputs()[4].volume, dev.outputs()[5].volume);

        dev.set_dim_with(true, -20.0).unwrap();
        assert!(dev.outputs()[2].volume < main_before.0);
        assert!(dev.outputs()[3].volume < main_before.1);
        assert!((dev.outputs()[4].volume - b_before.0).abs() < 1e-6);
        assert!((dev.outputs()[5].volume - b_before.1).abs() < 1e-6);
        assert!((dev.outputs()[0].volume - phones.0).abs() < 1e-6);
        assert!((dev.outputs()[1].volume - phones.1).abs() < 1e-6);
        dev.set_dim(false).unwrap();

        dev.set_speaker_b_linked(true).unwrap();
        let linked_before = (dev.outputs()[4].volume, dev.outputs()[5].volume);
        dev.set_dim_with(true, -20.0).unwrap();
        assert!(dev.outputs()[2].volume < main_before.0);
        assert!(dev.outputs()[3].volume < main_before.1);
        assert!(dev.outputs()[4].volume < linked_before.0);
        assert!(dev.outputs()[5].volume < linked_before.1);
        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[4].volume - linked_before.0).abs() < 1e-6);
        assert!((dev.outputs()[5].volume - linked_before.1).abs() < 1e-6);
    }

    #[test]
    fn ucx_speaker_b_link_follows_main_volume_changes() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.4).unwrap();
        dev.set_output_volume(2, 0, 0.8).unwrap();

        // Engaging the link keeps B's offset; it does not copy Main's level.
        dev.set_speaker_b_linked(true).unwrap();
        assert!((dev.outputs()[4].volume - 0.8).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - 0.8).abs() < 1e-5);

        // Moving Main moves B by the same dB delta (0.4 -> 0.25 is x0.625).
        dev.set_output_volume(1, 0, 0.25).unwrap();
        assert!((dev.outputs()[4].volume - 0.5).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - 0.5).abs() < 1e-5);

        // Bidirectional: moving B moves Main by the same delta (0.5 -> 0.4
        // is x0.8, so Main 0.25 -> 0.2).
        dev.set_output_volume(2, 0, 0.4).unwrap();
        assert!((dev.outputs()[2].volume - 0.2).abs() < 1e-5);
        assert!((dev.outputs()[3].volume - 0.2).abs() < 1e-5);

        dev.set_speaker_b_linked(false).unwrap();
        dev.set_output_volume(1, 0, 0.1).unwrap();
        assert!((dev.outputs()[4].volume - 0.4).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - 0.4).abs() < 1e-5);
    }

    #[test]
    fn ucx_backend_coupling_suppression_leaves_the_peer_to_the_backend() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.4).unwrap();
        dev.set_output_volume(2, 0, 0.8).unwrap();
        dev.set_speaker_b_linked(true).unwrap();

        dev.set_output_fader_coupling_suppressed(true);
        dev.set_output_volume(1, 0, 0.25).unwrap();
        assert!(
            (dev.outputs()[4].volume - 0.8).abs() < 1e-5,
            "suppressed device coupling leaves the peer untouched"
        );
        dev.set_output_fader_coupling_suppressed(false);
        dev.set_output_volume(1, 0, 0.2).unwrap();
        assert!(
            (dev.outputs()[4].volume - 0.64).abs() < 1e-5,
            "restoring device coupling keeps standalone behaviour"
        );
    }

    #[test]
    fn ucx_speaker_b_link_follows_dim() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, db_to_linear(-10.0)).unwrap();
        dev.set_output_volume(2, 0, db_to_linear(-5.0)).unwrap();
        dev.set_speaker_b_linked(true).unwrap();

        dev.set_dim_with(true, -20.0).unwrap();
        // Both drop by 20 dB; the +5 dB offset is preserved.
        assert!((dev.outputs()[4].volume - db_to_linear(-25.0)).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - db_to_linear(-25.0)).abs() < 1e-5);

        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[4].volume - db_to_linear(-5.0)).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - db_to_linear(-5.0)).abs() < 1e-5);
    }

    #[test]
    fn ucx_speaker_b_link_during_dim_preserves_the_offset() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.4).unwrap();
        dev.set_output_volume(2, 0, 0.8).unwrap();
        dev.set_speaker_b_linked(true).unwrap();

        dev.set_dim_with(true, -20.0).unwrap();
        // Both dimmed by 20 dB; the x2 offset is preserved.
        assert!((dev.outputs()[4].volume - 0.08).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - 0.08).abs() < 1e-5);

        // A Main move while Dim is engaged still couples B (x0.5).
        dev.set_output_volume(1, 0, 0.02).unwrap();
        assert!((dev.outputs()[4].volume - 0.04).abs() < 1e-5);

        // Dim release returns to the saved pre-Dim levels, offset intact.
        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[2].volume - 0.4).abs() < 1e-5);
        assert!((dev.outputs()[4].volume - 0.8).abs() < 1e-5);
    }

    #[test]
    fn uc_speaker_b_link_is_relative_and_bidirectional() {
        // The link is host-side on the UC too (UC spec: the link setting
        // produces no device write); the coupling must match the UCX.
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.4).unwrap();
        dev.set_output_volume(2, 0, 0.8).unwrap();
        dev.set_speaker_b_linked(true).unwrap();
        assert!((dev.outputs()[4].volume - 0.8).abs() < 1e-5);

        dev.set_output_volume(1, 0, 0.25).unwrap();
        assert!((dev.outputs()[4].volume - 0.5).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - 0.5).abs() < 1e-5);

        dev.set_output_volume(2, 0, 0.4).unwrap();
        assert!((dev.outputs()[2].volume - 0.2).abs() < 1e-5);
    }

    #[test]
    fn ucx_speaker_b_link_recall_preserves_offset() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, db_to_linear(-10.0)).unwrap();
        dev.set_output_volume(2, 0, db_to_linear(-20.0)).unwrap();
        dev.set_speaker_b_linked(true).unwrap();

        // Recall moves Main -10 -> -5 (+5 dB); B follows by +5, not to -5.
        dev.set_main_recall(-5.0).unwrap();
        assert!((dev.outputs()[2].volume - db_to_linear(-5.0)).abs() < 1e-5);
        assert!((dev.outputs()[4].volume - db_to_linear(-15.0)).abs() < 1e-5);
        assert!((dev.outputs()[5].volume - db_to_linear(-15.0)).abs() < 1e-5);
    }

    #[test]
    fn ucx_speaker_b_fx_return_copies_absolutely_to_the_partner_pair() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        // An unequal Main/MainB FX-return offset arrives through a
        // non-panel path (device read-back or scene restore), modelled
        // here by a suppressed write. A panel write copies absolutely.
        dev.set_output_fader_coupling_suppressed(true);
        dev.set_fx_return(2, -10.0).unwrap();
        dev.set_fx_return(4, -20.0).unwrap();
        dev.set_output_fader_coupling_suppressed(false);
        assert!((dev.outputs()[2].fx_return_db - (-10.0)).abs() < 1e-4);
        assert!((dev.outputs()[4].fx_return_db - (-20.0)).abs() < 1e-4);

        // Link off: a Main FX write still copies the absolute value to
        // the Speaker B pair; it does not preserve the offset.
        dev.set_fx_return(2, -5.0).unwrap();
        assert!((dev.outputs()[4].fx_return_db - (-5.0)).abs() < 1e-4);
        assert!((dev.outputs()[5].fx_return_db - (-5.0)).abs() < 1e-4);

        // Link on, from a fresh offset: the copy is absolute, not a
        // dB delta (Main -10 -> -7 would delta-gang B to -17).
        dev.set_output_fader_coupling_suppressed(true);
        dev.set_fx_return(2, -10.0).unwrap();
        dev.set_fx_return(4, -20.0).unwrap();
        dev.set_output_fader_coupling_suppressed(false);
        dev.set_speaker_b_linked(true).unwrap();
        dev.set_fx_return(2, -7.0).unwrap();
        assert!((dev.outputs()[4].fx_return_db - (-7.0)).abs() < 1e-4);
        assert!((dev.outputs()[5].fx_return_db - (-7.0)).abs() < 1e-4);

        // Bidirectional: a Speaker B write copies absolutely to Main.
        dev.set_fx_return(4, -18.0).unwrap();
        assert!((dev.outputs()[2].fx_return_db - (-18.0)).abs() < 1e-4);
        assert!((dev.outputs()[3].fx_return_db - (-18.0)).abs() < 1e-4);
    }

    #[test]
    fn ucx_scene_restore_keeps_an_unequal_speaker_b_fx_return_pair() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_speaker_b_linked(true).unwrap();
        // The offset is created through a suppressed (restore-like)
        // path, as a device read-back would present it.
        dev.set_output_fader_coupling_suppressed(true);
        dev.set_fx_return(2, -10.0).unwrap();
        dev.set_fx_return(4, -20.0).unwrap();
        dev.set_output_fader_coupling_suppressed(false);
        let scene = dev.capture_scene();

        // Restore writes the saved FX returns as-is; the absolute
        // partner copy must not homogenise the restored pair.
        dev.apply_scene(&scene).unwrap();
        assert!((dev.outputs()[2].fx_return_db - (-10.0)).abs() < 1e-4);
        assert!((dev.outputs()[3].fx_return_db - (-10.0)).abs() < 1e-4);
        assert!((dev.outputs()[4].fx_return_db - (-20.0)).abs() < 1e-4);
        assert!((dev.outputs()[5].fx_return_db - (-20.0)).abs() < 1e-4);
    }

    #[test]
    fn ucx_scene_restore_keeps_linked_pair_levels() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.4).unwrap();
        dev.set_output_volume(2, 0, 0.8).unwrap();
        dev.set_speaker_b_linked(true).unwrap();
        let scene = dev.capture_scene();

        // Restoring the scene writes the pair levels as-is; the coupling
        // must not re-gang them during the bulk write.
        dev.apply_scene(&scene).unwrap();
        assert!((dev.outputs()[2].volume - 0.4).abs() < 1e-5);
        assert!((dev.outputs()[4].volume - 0.8).abs() < 1e-5);
    }

    #[test]
    fn ucx_muted_output_fader_write_reaches_the_device() {
        // A muted UCX output keeps its fader word (NN00) independent of the
        // mute bit (NN02). A fader write while muted must still move the
        // device fader, or a scene restore leaves it stale and the startup
        // comparison flags a mismatch.
        let (mut dev, writes) = open(Model::Ucx);
        let idx = 8;
        dev.set_output_linked(idx / 2, false).unwrap();
        dev.set_mute(ChannelId::Output(idx), true).unwrap();
        writes.lock().unwrap().clear();
        dev.set_output_volume(idx / 2, idx % 2, 0.5).unwrap();
        let reg = Fireface::ucx_output_reg(idx, 0x00).expect("output fader register");
        let tenths = ucx::linear_to_tenths(0.5);
        assert!(
            written_words(&writes).contains(&(reg, tenths)),
            "the muted output's fader word is written"
        );
        assert!((dev.outputs()[idx].volume - 0.5).abs() < 1e-5);
    }

    #[test]
    fn ucx_muted_output_fader_move_survives_unmute() {
        let (mut dev, writes) = open(Model::Ucx);
        let idx = 8;
        dev.set_output_linked(idx / 2, false).unwrap();
        dev.set_output_volume(idx / 2, idx % 2, 0.3).unwrap();
        dev.set_mute(ChannelId::Output(idx), true).unwrap();
        dev.set_volume(ChannelId::Output(idx), 0, 0.8).unwrap();
        dev.set_mute(ChannelId::Output(idx), false).unwrap();
        // Unmute restores the latest level, not the pre-mute one, and the
        // device fader already carries it.
        assert!((dev.outputs()[idx].volume - 0.8).abs() < 1e-5);
        let reg = Fireface::ucx_output_reg(idx, 0x00).expect("output fader register");
        let tenths = ucx::linear_to_tenths(0.8);
        assert!(
            written_words(&writes).contains(&(reg, tenths)),
            "the moved level reached the device fader while muted"
        );
    }

    #[test]
    fn uc_muted_output_fader_is_deferred_to_unmute() {
        // The UC output fader word is the mute mechanism (mute writes zero),
        // so a fader move while muted writes nothing; the level is held and
        // restored on unmute.
        let (mut dev, writes) = open(Model::Uc);
        let idx = 0;
        dev.set_output_volume(idx / 2, idx % 2, 0.3).unwrap();
        dev.set_mute(ChannelId::Output(idx), true).unwrap();
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Output(idx), 0, 0.8).unwrap();
        assert!(
            writes.lock().unwrap().is_empty(),
            "a muted UC output fader write is deferred"
        );
        assert!((dev.outputs()[idx].volume - 0.8).abs() < 1e-5);
        dev.set_mute(ChannelId::Output(idx), false).unwrap();
        assert!((dev.outputs()[idx].volume - 0.8).abs() < 1e-5);
    }

    #[test]
    fn ucx_speaker_b_mode_word_keeps_the_output_mute_bit() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.outputs[4].mute = true;
        dev.outputs[5].mute = true;
        writes.lock().unwrap().clear();
        dev.set_speaker_b(true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x1402, 1)));
        assert!(words.contains(&(0x1502, 1)));
    }

    #[test]
    fn ucx_output_mode_write_never_unmutes_the_inactive_monitor() {
        // A monitor controller must never leak audio through the inactive
        // monitor, even mid-scene: every output-mode write carries the correct
        // monitor-mute bit, not just a later reconcile pass. A scene apply
        // writes every output mode before it reconciles, so an inactive pair
        // must already be muted in that write.
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();

        // Speaker B off: pair 2 (B) is inactive and must stay monitor-muted.
        dev.set_speaker_b(false).unwrap();
        writes.lock().unwrap().clear();
        dev.ucx_write_output_mode(4, false).unwrap();
        dev.ucx_write_output_mode(5, false).unwrap();
        let w = written_words(&writes);
        assert!(
            w.contains(&(0x1402, 2)),
            "inactive B left stays monitor-muted"
        );
        assert!(
            w.contains(&(0x1502, 2)),
            "inactive B right stays monitor-muted"
        );
        // The active Main pair is not monitor-muted while Speaker B is off.
        writes.lock().unwrap().clear();
        dev.ucx_write_output_mode(2, false).unwrap();
        assert!(
            written_words(&writes).contains(&(0x1202, 0)),
            "active Main not monitor-muted"
        );

        // Speaker B on: pair 1 (Main) becomes inactive and must stay muted.
        dev.set_speaker_b(true).unwrap();
        writes.lock().unwrap().clear();
        dev.ucx_write_output_mode(2, false).unwrap();
        dev.ucx_write_output_mode(3, false).unwrap();
        let w = written_words(&writes);
        assert!(
            w.contains(&(0x1202, 2)),
            "inactive Main left stays monitor-muted"
        );
        assert!(
            w.contains(&(0x1302, 2)),
            "inactive Main right stays monitor-muted"
        );
        writes.lock().unwrap().clear();
        dev.ucx_write_output_mode(4, false).unwrap();
        assert!(
            written_words(&writes).contains(&(0x1402, 0)),
            "active B not monitor-muted"
        );
    }

    #[test]
    fn ucx_assignment_establishes_with_speaker_b_active_from_a_scene() {
        let (mut dev, _writes) = open(Model::Ucx);
        // The startup inconsistency this fixes: a scene loaded Speaker B
        // active while the live assignment is still unset. Establishing the
        // assignment must not abort on the active flag (the old code released
        // Speaker B first, which errored on the missing Main Out).
        dev.settings.speaker_b = true;
        dev.settings.main_out = None;
        dev.settings.main_b_out = None;
        dev.set_main_out(Some(1)).unwrap();
        assert_eq!(dev.settings.main_out, Some(1));
        dev.set_main_out_b(Some(0)).unwrap();
        assert_eq!(dev.settings.main_b_out, Some(0));
        // With the assignment established, the saved Speaker B state restores
        // and toggles freely.
        dev.set_speaker_b(true).unwrap();
        assert!(dev.settings.speaker_b);
        dev.set_speaker_b(false).unwrap();
        assert!(!dev.settings.speaker_b);
        dev.set_speaker_b(true).unwrap();
        assert!(dev.settings.speaker_b);
    }

    #[test]
    fn uc_assignment_establishes_with_speaker_b_active_from_a_scene() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.settings.speaker_b = true;
        dev.settings.main_out = None;
        dev.settings.main_b_out = None;
        dev.set_main_out(Some(1)).unwrap();
        assert_eq!(dev.settings.main_out, Some(1));
        dev.set_main_out_b(Some(0)).unwrap();
        assert_eq!(dev.settings.main_b_out, Some(0));
        dev.set_speaker_b(true).unwrap();
        assert!(dev.settings.speaker_b);
        dev.set_speaker_b(false).unwrap();
        assert!(!dev.settings.speaker_b);
    }

    #[test]
    fn speaker_b_off_tolerates_a_missing_assignment() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.speaker_b = true;
        dev.settings.main_out = None;
        dev.settings.main_b_out = None;
        // Turning Speaker B off clears the flag without an assignment; turning
        // it on still requires one.
        dev.set_speaker_b(false).unwrap();
        assert!(!dev.settings.speaker_b);
        assert!(dev.set_speaker_b(true).is_err());
    }

    #[test]
    fn ucx_scene_apply_restores_speaker_b_against_an_established_assignment() {
        // The startup sequence: establish the assignment first, then apply the
        // saved scene. Speaker B active must restore, not be cleared.
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(0)).unwrap();
        let mut scene = dev.capture_scene();
        scene.settings.speaker_b = true;
        scene.settings.dim = false;
        dev.settings.speaker_b = false;
        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings().speaker_b);
    }

    #[test]
    fn uc_scene_apply_restores_speaker_b_against_an_established_assignment() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(0)).unwrap();
        let mut scene = dev.capture_scene();
        scene.settings.speaker_b = true;
        scene.settings.dim = false;
        dev.settings.speaker_b = false;
        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings().speaker_b);
    }

    #[test]
    fn ucx_recall_sets_main_out_and_respects_dim() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(3)).unwrap();

        dev.set_main_recall(-10.0).unwrap();
        let level = db_to_linear(-10.0);
        assert!((dev.outputs()[6].volume - level).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - level).abs() < 1e-6);

        dev.set_dim_with(true, -20.0).unwrap();
        let dimmed = db_to_linear(-30.0);
        assert!((dev.outputs()[6].volume - dimmed).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - dimmed).abs() < 1e-6);

        dev.set_main_recall(-15.0).unwrap();
        let recalled = db_to_linear(-15.0);
        let recalled_dimmed = db_to_linear(-35.0);
        assert!((dev.outputs()[6].volume - recalled_dimmed).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - recalled_dimmed).abs() < 1e-6);

        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[6].volume - recalled).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - recalled).abs() < 1e-6);
    }

    #[test]
    fn ucx_clearing_main_out_b_clears_the_assignment_and_monitor_state() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(6)).unwrap();
        dev.settings.speaker_b = true;
        writes.lock().unwrap().clear();

        dev.set_main_out_b(None).unwrap();
        assert_eq!(dev.settings().main_b_out, None);
        assert!(!dev.settings().speaker_b);
        let words = written_words(&writes);
        assert!(words.contains(&(0x3d00, 0)));
    }

    #[test]
    fn ucx_mono_writes_the_monitor_flags() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f9e, 2)));
        assert!(words.contains(&(0x3f98, 0x83ff)));
        assert!(dev.settings().mono);

        writes.lock().unwrap().clear();
        dev.set_mono(false).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f9e, 0)));
        assert!(words.contains(&(0x3f98, 0xffff)));
        assert!(!dev.settings().mono);
    }

    #[test]
    fn ucx_mono_preserves_an_active_talkback_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.talkback_active = true;
        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f9e, 3)));
    }

    #[test]
    fn ucx_control_room_scene_carries_speaker_b() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.speaker_b = true;
        let scene = dev.capture_scene();
        assert!(scene.settings.speaker_b);
    }

    #[test]
    fn ucx_control_room_scene_does_not_carry_runtime_external_input() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.external_input = true;
        let scene = dev.capture_scene();
        assert!(!scene.settings.external_input);
    }

    #[test]
    fn ucx_scene_apply_applies_the_saved_speaker_b_state() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.settings.speaker_b = true;
        let mut scene = dev.capture_scene();
        scene.settings.speaker_b = false;
        dev.apply_scene(&scene).unwrap();
        assert!(!dev.settings().speaker_b);
    }

    #[test]
    fn ucx_scene_apply_restores_mono_and_mute_fx() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.settings.mono = true;
        dev.settings.mute_fx = true;
        let scene = dev.capture_scene();
        dev.settings.mono = false;
        dev.settings.mute_fx = false;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f9e, 2)));
        assert!(words.contains(&(0x3f98, 0x83ff)));
        assert!(words.contains(&(0x1203, 0xfd76)));
        assert!(words.contains(&(0x1403, 0xfd76)));
        assert!(dev.settings().mono);
        assert!(dev.settings().mute_fx);
    }

    #[test]
    fn ucx_mute_fx_mutes_both_monitor_pairs() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        // Internal order is Phones, AN1/2, AN3/4...; Main is AN1/2 and
        // Speaker B is AN3/4. Phones must not be touched. Mute FX covers
        // both monitor pairs so it survives a Main/Speaker B switch.
        dev.outputs[0].fx_return_db = -60.0;
        dev.outputs[1].fx_return_db = -60.0;
        dev.outputs[2].fx_return_db = -12.3;
        dev.outputs[3].fx_return_db = -12.3;
        dev.outputs[4].fx_return_db = -45.5;
        dev.outputs[5].fx_return_db = -45.5;
        dev.set_mute_fx(true).unwrap();
        let words = written_words(&writes);
        for reg in [0x1203, 0x1303, 0x1403, 0x1503] {
            assert!(words.contains(&(reg, 0xfd76)), "missing FX mute {reg:04x}");
        }
        writes.lock().unwrap().clear();
        dev.set_mute_fx(false).unwrap();
        let words = written_words(&writes);
        // Only the Main pair's FX returns are saved; the release writes the
        // saved Main-left value to both MainB sides as well.
        assert!(words.contains(&(0x1203, (-123i16) as u16)));
        assert!(words.contains(&(0x1303, (-123i16) as u16)));
        assert!(words.contains(&(0x1403, (-123i16) as u16)));
        assert!(words.contains(&(0x1503, (-123i16) as u16)));
        assert!(!words.iter().any(|(r, _)| *r == 0x1803 || *r == 0x1903));
    }

    #[test]
    fn ucx_external_input_routes_the_source_pair_and_sets_the_monitor_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.outputs[2].fx_return_db = -12.3;
        dev.outputs[3].fx_return_db = -24.0;
        dev.outputs[4].fx_return_db = -45.5;
        dev.outputs[5].fx_return_db = -45.5;
        writes.lock().unwrap().clear();
        dev.set_external_input(true, Some(0), -6.0).unwrap();
        let words = written_words(&writes);
        // Both monitor pairs (Main AN1/2 and Speaker B AN3/4) carry the
        // selected source pair at -6 dB; the Source A side goes to the left
        // block, Source B to the right.
        let gain = ucx::matrix_gain(10f64.powf(-6.0 / 20.0));
        for dsp in [0u8, 2] {
            assert!(words.contains(&(ucx::matrix_reg(dsp, Source::Input(0)), gain)));
        }
        for dsp in [1u8, 3] {
            assert!(words.contains(&(ucx::matrix_reg(dsp, Source::Input(1)), gain)));
        }
        // Both monitor pairs mute their FX returns; Phones is untouched.
        for reg in [0x1203, 0x1303, 0x1403, 0x1503] {
            assert!(words.contains(&(reg, 0xfd76)), "missing FX mute {reg:04x}");
        }
        assert!(!words
            .iter()
            .any(|(reg, _)| *reg == 0x1803 || *reg == 0x1903));
        assert!(words.contains(&(0x3f9e, 0x20)));
        assert!(dev.settings().external_input);

        writes.lock().unwrap().clear();
        dev.set_external_input(false, None, 0.0).unwrap();
        let words = written_words(&writes);
        // Only the Main pair's FX returns are saved; the release writes the
        // saved Main-left value to both MainB sides as well.
        assert!(words.contains(&(0x1203, (-123i16) as u16)));
        assert!(words.contains(&(0x1303, (-240i16) as u16)));
        assert!(words.contains(&(0x1403, (-123i16) as u16)));
        assert!(words.contains(&(0x1503, (-123i16) as u16)));
        assert!(words.contains(&(0x3f9e, 0)));
        assert!(!dev.settings().external_input);
    }

    #[test]
    fn ucx_cue_copies_the_source_submix_to_the_target_and_restores() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_cue_target(Some(0)).unwrap();
        // Seed the source submix the cue copies and restores.
        for input in dev.inputs.iter_mut() {
            input.volumes.iter_mut().for_each(|v| *v = 1.0);
        }
        for playback in dev.playbacks.iter_mut() {
            playback.volumes.iter_mut().for_each(|v| *v = 1.0);
        }
        dev.inputs[0].volumes[1] = 0.5;
        dev.inputs[0].pans[1] = 0;
        writes.lock().unwrap().clear();

        // Channel 2 is the AN 1/2 base; the pair is linked.
        dev.set_cue(2, true).unwrap();
        let words = written_words(&writes);
        let centre = ucx::matrix_gain(0.5 * std::f32::consts::FRAC_1_SQRT_2 as f64);
        assert!(words.contains(&(ucx::matrix_reg(6, Source::Input(0)), centre)));
        assert!(words.contains(&(0x18e0, ucx::fader_level(ucx::linear_to_tenths(0.5) as i16))));
        assert!(words.contains(&(0x1803, 0xfd76)));
        assert!(words.contains(&(0x1903, 0xfd76)));
        assert!(words.contains(&(0x3f98, 0xfcc0)));
        assert!(dev.outputs()[2].cue);
        assert!(dev.outputs()[3].cue);
        assert!(!dev.outputs()[0].cue);

        writes.lock().unwrap().clear();
        dev.set_cue(2, false).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f98, 0xffff)));
        let centre = ucx::matrix_gain(std::f32::consts::FRAC_1_SQRT_2 as f64);
        assert!(words.contains(&(0x4180, centre)));
        assert!(!dev.outputs()[2].cue);
        assert!(!dev.outputs()[3].cue);
    }

    #[test]
    fn uc_cue_marks_the_cued_pair_so_the_strip_lights_and_releases() {
        // Regression: uc_set_cue copied the submix but never set the
        // output cue flags, so the GUI button stayed dark and the next
        // press re-engaged instead of releasing.
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_cue_target(Some(0)).unwrap();
        dev.set_cue(2, true).unwrap();
        assert!(dev.outputs()[2].cue);
        assert!(dev.outputs()[3].cue);
        assert!(!dev.outputs()[0].cue);
        dev.set_cue(2, false).unwrap();
        assert!(!dev.outputs()[2].cue);
        assert!(!dev.outputs()[3].cue);
    }

    #[test]
    fn ucx_cue_uses_the_main_target_mask_when_the_target_is_main() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(0)).unwrap();
        dev.set_cue_target(Some(0)).unwrap();
        writes.lock().unwrap().clear();
        dev.set_cue(2, true).unwrap();
        assert!(written_words(&writes).contains(&(0x3f98, 0xfc40)));
    }

    #[test]
    fn ucx_cue_split_side_uses_the_selected_dsp_and_flag() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_cue_target(Some(1)).unwrap();
        // PH 7/8 is internal pair 0; cue its odd side, DSP channel 7.
        dev.set_output_linked(0, false).unwrap();
        writes.lock().unwrap().clear();

        dev.set_cue(1, true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x3f98, 0xfc47)));
        assert_eq!(dev.cue(), Some(1));
        assert!(dev.outputs()[1].cue);
        assert!(!dev.outputs()[0].cue);

        dev.set_cue(1, false).unwrap();
        assert_eq!(dev.cue(), None);
        assert!(!dev.outputs()[1].cue);
    }

    #[test]
    fn ucx_pfl_routes_the_input_at_unity_and_restores_the_target() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_cue_target(Some(0)).unwrap();
        dev.set_pfl_mode(true, true).unwrap();
        writes.lock().unwrap().clear();
        dev.set_pfl(ChannelId::Input(0), true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(ucx::matrix_reg(6, Source::Input(0)), ucx::matrix_gain(1.0))));
        assert!(dev.inputs[0].pfl);
        assert!(words.contains(&(0x1803, 0xfd76)));
        assert!(words.contains(&(0x1903, 0xfd76)));

        writes.lock().unwrap().clear();
        dev.set_pfl(ChannelId::Input(0), false).unwrap();
        assert!(!dev.inputs[0].pfl);
        // The target FX returns come back and the listening set is empty.
        assert!(words.contains(&(0x1803, 0xfd76)));
        assert!(words.contains(&(0x1903, 0xfd76)));
        assert!(dev.pfl_active.is_empty());
    }

    #[test]
    fn ucx_pfl_exclusive_keeps_only_one_input_pair() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_cue_target(Some(0)).unwrap();
        dev.set_pfl_mode(true, true).unwrap();
        dev.set_pfl(ChannelId::Input(0), true).unwrap();
        dev.set_pfl(ChannelId::Input(2), true).unwrap();
        assert!(dev.pfl_active.contains(&ChannelId::Input(2)));
        assert!(!dev.pfl_active.contains(&ChannelId::Input(0)));
        assert!(!dev.inputs[0].pfl);
        assert!(dev.inputs[2].pfl);
        dev.set_pfl(ChannelId::Input(2), false).unwrap();
        assert!(dev.pfl_active.is_empty());
    }

    #[test]
    fn ucx_playback_pfl_routes_the_pair_and_keeps_solo_separate() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_cue_target(Some(0)).unwrap();
        dev.set_pfl_mode(true, false).unwrap();
        writes.lock().unwrap().clear();
        dev.set_pfl(ChannelId::Playback(0), true).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(
            ucx::matrix_reg(6, Source::Playback(0)),
            ucx::matrix_gain(1.0)
        )));
        assert!(words.contains(&(
            ucx::matrix_reg(7, Source::Playback(1)),
            ucx::matrix_gain(1.0)
        )));
        assert!(dev.playbacks[0].pfl);
        assert!(!dev.playbacks[0].solo);

        // Leaving PFL Mode restores the target but keeps the stored PFL.
        dev.set_pfl_mode(false, false).unwrap();
        assert!(dev.playbacks[0].pfl);

        // Entering PFL Mode cues the stored set again.
        writes.lock().unwrap().clear();
        dev.set_pfl_mode(true, false).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(
            ucx::matrix_reg(6, Source::Playback(0)),
            ucx::matrix_gain(1.0)
        )));
    }

    #[test]
    fn ucx_exclusive_solo_keeps_one_control_and_leaves_pfl_state() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_pfl_mode(false, true).unwrap();
        dev.set_solo(ChannelId::Input(0), true).unwrap();
        dev.set_solo(ChannelId::Input(2), true).unwrap();
        assert!(!dev.inputs[0].solo);
        assert!(dev.inputs[2].solo);

        dev.set_pfl(ChannelId::Input(0), true).unwrap();
        assert!(dev.inputs[0].pfl);
        // PFL does not clear Solo and Solo does not clear PFL.
        assert!(dev.inputs[2].solo);
        dev.set_solo(ChannelId::Input(4), true).unwrap();
        assert!(!dev.inputs[2].solo);
        assert!(dev.inputs[0].pfl);
    }

    #[test]
    fn ucx_scene_apply_normalises_linked_eq_and_clamps_fx_return() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.settings.input_pair_link = vec![true, false, false];
        scene.inputs[0].eq = Some(InputEq {
            enabled: true,
            low_cut_enabled: true,
            ..Default::default()
        });
        scene.inputs[1].eq = Some(InputEq::default());
        scene.outputs[2].fx_return_db = 6.0;
        scene.outputs[3].fx_return_db = 6.0;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x0020, 1)));
        assert!(words.contains(&(0x0120, 1)));
        assert!(words.contains(&(0x0040, 1)));
        assert!(words.contains(&(0x0140, 1)));
        assert!(words.contains(&(0x1203, 0)));
        assert!(words.contains(&(0x1303, 0)));
        assert!(dev.inputs()[1].eq.unwrap().enabled);
        assert_eq!(dev.outputs()[2].fx_return_db, 0.0);
    }

    #[test]
    fn ucx_load_scene_model_is_write_free() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.outputs[0].volume = 0.25;
        writes.lock().unwrap().clear();
        dev.load_scene_model(&scene).unwrap();
        assert!(
            written_words(&writes).is_empty(),
            "dry-run scene load wrote device words"
        );
        assert!((dev.outputs()[0].volume - 0.25).abs() < 1e-6);
    }

    #[test]
    fn device_setting_differences_cover_switches_and_refs_not_gains() {
        let (dev, _writes) = open(Model::Uc);
        let scene = dev.capture_scene();
        let mut state = ReadableState {
            from_word_dump: false,
            clock_source: "Optical".into(),
            word_clock_termination: !scene.settings.word_clock_termination,
            line_out_ref: (scene.settings.line_out_ref + 1) % 4,
            line_in_ref: (scene.settings.line_in_ref + 1) % 4,
            phones_ref: (scene.settings.phones_ref + 1) % 4,
            phantom: [!scene.inputs[0].phantom, false],
            ..Default::default()
        };
        state.input_gain.push((0, 30));
        let diffs = state.device_setting_differences(&scene);
        let joined = diffs.join("\n");
        assert!(joined.contains("48 V"), "{joined}");
        assert!(joined.contains("Line Out reference"), "{joined}");
        assert!(joined.contains("Line In reference"), "{joined}");
        assert!(joined.contains("Phones reference"), "{joined}");
        assert!(!joined.contains("Clock source"), "{joined}");
        assert!(!joined.contains("Word clock"), "{joined}");
        assert!(!joined.contains("gain"), "{joined}");
    }

    #[test]
    fn ucx_startup_dump_capture_does_not_overwrite_the_model() {
        let (mut dev, _writes) = open(Model::Ucx);
        let before = dev.inputs()[0].gain;
        for addr in 0x8000..0x8000 + 1500 {
            dev.state_words.insert(addr, 0);
        }
        dev.startup_dump_pending = true;
        dev.startup_dump_started = Instant::now();
        dev.apply_ucx_state_word(0x0007, 300);
        assert_eq!(dev.inputs()[0].gain, before);
        assert_eq!(dev.device_input_gain.get(&0), Some(&30));
        let sentinel = dev_profile_sentinel(&dev);
        dev.apply_ucx_state_word(sentinel, 0);
        // The sentinel ends the monitor/clock family, not the upload: the
        // snapshot finishes once no poll adds a new distinct address.
        // The first poll only records the count.
        assert!(dev.startup_dump_pending);
        dev.poll_events().expect("poll records the complete count");
        assert!(dev.startup_dump_pending);
        // A repeated address is live-stream traffic, not dump growth.
        dev.apply_ucx_state_word(sentinel, 7);
        dev.poll_events().expect("first stable poll");
        assert!(dev.startup_dump_pending);
        dev.poll_events().expect("second stable poll finishes");
        assert!(!dev.startup_dump_pending);
        assert!(dev.pre_connect_words.contains_key(&sentinel));
        assert_eq!(dev.inputs()[0].gain, before);
    }

    #[test]
    fn packed_startup_capture_decodes_through_the_profile_decoder() {
        fn packed(address: u16, value: u16) -> u32 {
            let mut word = (u32::from(address) << 16) | u32::from(value);
            if word.count_ones() % 2 == 0 {
                word |= 1 << 31;
            }
            word
        }
        let (mut dev, _writes) = open(Model::Ucx);
        // The pending capture's class is the packed UsbH19 class.
        // The completion poll still reads the unit profile's spec,
        // so the word map carries that class's sentinel and count.
        let crate::profile::StartupCapture::WordDump(spec) =
            crate::profile::ProfileId::UcxIi.startup_capture()
        else {
            panic!("the packed class states a word-dump transfer");
        };
        assert_eq!(spec.decoder, crate::profile::DumpDecoder::UsbH19);
        dev.startup_dump_spec = Some(spec);
        dev.startup_dump_pending = true;
        dev.startup_dump_started = Instant::now();
        for addr in 0x8000..0x8000 + 1500 {
            dev.state_words.insert(addr, 0);
        }
        // Level and pan halves of one matrix cell share an address.
        dev.apply_packed_startup_word(packed(0x2100, 0x0030));
        dev.apply_packed_startup_word(packed(0x2100, 0x8000 | 50));
        dev.apply_packed_startup_word(packed(spec.completion_sentinel, 0x1200));
        dev.apply_ucx_state_word(0x3d46, 0);
        dev.poll_events().expect("poll records the complete count");
        dev.poll_events().expect("first stable poll finishes or records");
        dev.poll_events().expect("second stable poll finishes");
        assert!(!dev.startup_dump_pending);
        let dump = dev
            .decoded_startup_dump()
            .expect("the finished capture is decoded");
        assert_eq!(dump.decoder, crate::profile::DumpDecoder::UsbH19);
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x12));
        assert_eq!(dump.raw_stream.len(), 3);
        assert_eq!(dump.matrix_level_pan(4, 0), (Some(4.8), Some(0.5)));
    }

    /// The completion sentinel this unit class declares in the profile
    /// store. Tests seed the wire with the named word, never a literal.
    fn dev_profile_sentinel(dev: &Fireface) -> u16 {
        match dev.profile.startup_capture() {
            crate::profile::StartupCapture::WordDump(spec) => spec.completion_sentinel,
            other => panic!("expected a word-dump class, got {other:?}"),
        }
    }

    #[test]
    fn a_dump_is_complete_only_with_the_sentinel_and_enough_words() {
        let spec = crate::profile::ProfileId::UcxIf0
            .startup_capture();
        let crate::profile::StartupCapture::WordDump(spec) = spec else {
            panic!("the verified dump class states a word-dump transfer");
        };
        let mut words: std::collections::HashMap<u16, u16> =
            (0..1600).map(|addr| (addr, 0)).collect();
        assert!(!dump_is_complete(&words, &spec));
        words.insert(spec.completion_sentinel, 0);
        assert!(dump_is_complete(&words, &spec));
        let short: std::collections::HashMap<u16, u16> =
            [(spec.completion_sentinel, 0)].into_iter().collect();
        assert!(!dump_is_complete(&short, &spec));
    }

    #[test]
    fn ucx_changing_the_dim_amount_updates_the_active_dim() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(3)).unwrap();
        let level = db_to_linear(-10.0);
        dev.outputs[6].volume = level;
        dev.outputs[7].volume = level;

        dev.set_dim_with(true, -20.0).unwrap();
        let dimmed = db_to_linear(-30.0);
        assert!((dev.outputs()[6].volume - dimmed).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - dimmed).abs() < 1e-6);

        dev.set_dim_with(true, -30.0).unwrap();
        let deeper = db_to_linear(-40.0);
        assert!((dev.outputs()[6].volume - deeper).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - deeper).abs() < 1e-6);

        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[6].volume - level).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - level).abs() < 1e-6);
    }

    #[test]
    fn ucx_reassigning_main_out_releases_dim_first() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(3)).unwrap();
        let level = db_to_linear(-10.0);
        dev.outputs[6].volume = level;
        dev.outputs[7].volume = level;
        dev.set_dim_with(true, -20.0).unwrap();
        assert!(dev.settings().dim);

        dev.set_main_out(Some(1)).unwrap();
        assert!(!dev.settings().dim);
        assert!((dev.outputs()[6].volume - level).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - level).abs() < 1e-6);
        assert_eq!(dev.settings().main_out, Some(1));
    }

    #[test]
    fn ucx_assigning_main_keeps_the_pair_level() {
        // Assigning a pair to Main must not reset its level to unity.
        let (mut dev, _writes) = open(Model::Ucx);
        let level = db_to_linear(-15.0);
        dev.outputs[2].volume = level;
        dev.outputs[3].volume = level;
        dev.set_output_linked(1, true).unwrap();
        dev.set_main_out(Some(1)).unwrap();
        dev.set_speaker_b_linked(true).unwrap();
        assert!((dev.outputs()[2].volume - level).abs() < 1e-4);
        assert!((dev.outputs()[3].volume - level).abs() < 1e-4);
    }

    #[test]
    fn ucx_assigning_main_links_a_split_pair_without_resetting_it() {
        // A split pair is linked on assignment; the pair level is the louder
        // side, not unity.
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_output_linked(1, false).unwrap();
        let level = db_to_linear(-15.0);
        dev.outputs[2].volume = level;
        dev.outputs[3].volume = level;
        dev.set_output_linked(1, true).unwrap();
        dev.set_main_out(Some(1)).unwrap();
        assert!((dev.outputs()[2].volume - level).abs() < 1e-4);
        assert!((dev.outputs()[3].volume - level).abs() < 1e-4);
    }

    #[test]
    fn ucx_speaker_b_link_keeps_the_b_offset() {
        // Engaging the link keeps the B pair's offset below Main; it does
        // not copy Main's absolute level (which would jump B to unity).
        let (mut dev, _writes) = open(Model::Ucx);
        let main_level = db_to_linear(-15.0);
        let b_level = db_to_linear(-20.0);
        dev.outputs[2].volume = main_level;
        dev.outputs[3].volume = main_level;
        dev.outputs[0].volume = b_level;
        dev.outputs[1].volume = b_level;
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(0)).unwrap();
        dev.set_speaker_b_linked(true).unwrap();
        dev.set_speaker_b(true).unwrap();
        assert!((dev.outputs()[0].volume - b_level).abs() < 1e-4);
        assert!((dev.outputs()[1].volume - b_level).abs() < 1e-4);
    }

    #[test]
    fn uc_assigning_main_keeps_the_pair_level() {
        let (mut dev, _writes) = open(Model::Uc);
        let level = db_to_linear(-15.0);
        dev.outputs[2].volume = level;
        dev.outputs[3].volume = level;
        dev.set_output_linked(1, true).unwrap();
        dev.set_main_out(Some(1)).unwrap();
        assert!((dev.outputs()[2].volume - level).abs() < 1e-4);
        assert!((dev.outputs()[3].volume - level).abs() < 1e-4);
    }

    #[test]
    fn ucx_dim_without_a_main_out_does_not_fall_back_to_phones() {
        let (mut dev, _writes) = open(Model::Ucx);
        let before = (dev.outputs()[0].volume, dev.outputs()[1].volume);

        let error = dev.set_dim_with(true, -20.0).unwrap_err();
        assert!(matches!(error, Error::InvalidChannel(_)));
        assert!(!dev.settings().dim);
        assert!((dev.outputs()[0].volume - before.0).abs() < 1e-6);
        assert!((dev.outputs()[1].volume - before.1).abs() < 1e-6);
    }

    #[test]
    fn ucx_recall_without_a_main_out_does_not_fall_back_to_phones() {
        let (mut dev, _writes) = open(Model::Ucx);
        let before = (dev.outputs()[0].volume, dev.outputs()[1].volume);

        let error = dev.set_main_recall(-10.0).unwrap_err();
        assert!(matches!(error, Error::InvalidChannel(_)));
        assert!((dev.outputs()[0].volume - before.0).abs() < 1e-6);
        assert!((dev.outputs()[1].volume - before.1).abs() < 1e-6);
    }

    #[test]
    fn ucx_scene_apply_restores_dim_once() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(3)).unwrap();
        let level = db_to_linear(-20.0);
        dev.outputs[6].volume = level;
        dev.outputs[7].volume = level;
        dev.set_dim_with(true, -20.0).unwrap();

        let scene = dev.capture_scene();
        let dimmed = db_to_linear(-40.0);
        assert!(scene.settings.dim);
        assert!((scene.outputs[6].volume - dimmed).abs() < 1e-6);
        assert!((scene.outputs[7].volume - dimmed).abs() < 1e-6);
        assert_eq!(scene.settings.dim_saved.len(), 1);

        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings().dim);
        assert!((dev.outputs()[6].volume - dimmed).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - dimmed).abs() < 1e-6);

        // A second apply must not apply the attenuation again.
        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings().dim);
        assert!((dev.outputs()[6].volume - dimmed).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - dimmed).abs() < 1e-6);

        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[6].volume - level).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - level).abs() < 1e-6);
    }

    #[test]
    fn ucx_captured_scene_keeps_dim_and_its_amount() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(3)).unwrap();
        dev.set_dim_with(true, -30.0).unwrap();

        let scene = dev.capture_scene();
        assert!(scene.settings.dim);
        assert!((scene.settings.dim_amount_db - -30.0).abs() < 1e-6);
        assert!(!scene.settings.dim_saved.is_empty());
    }

    #[test]
    fn ucx_scene_apply_keeps_the_live_main_out_assignment() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();

        let mut scene = dev.capture_scene();
        // A scene can carry an older assignment; the live Control Room
        // configuration wins.
        scene.settings.main_out = Some(3);
        dev.apply_scene(&scene).unwrap();
        assert_eq!(dev.settings().main_out, Some(1));
    }

    #[test]
    fn ucx_clearing_main_out_clears_the_assignment() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out(None).unwrap();
        assert_eq!(dev.settings().main_out, None);
    }

    #[test]
    fn ucx_playback_mute_preserves_the_fader_level() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_playback_volume(0, 0, 0, 0.4).unwrap();
        let before = dev.playbacks()[0].volumes.clone();
        assert!(before[0] > 0.0);

        dev.set_mute(ChannelId::Playback(0), true).unwrap();
        assert!(dev.playbacks()[0].mute);
        assert_eq!(dev.playbacks()[0].volumes, before, "muting keeps the fader");

        dev.set_mute(ChannelId::Playback(0), false).unwrap();
        assert!(!dev.playbacks()[0].mute);
        assert_eq!(
            dev.playbacks()[0].volumes,
            before,
            "unmuting restores the fader, not zero"
        );
    }

    #[test]
    fn ucx_input_mute_preserves_the_fader_level() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_volume(0, 0, 0, 0.35).unwrap();
        let before = dev.inputs()[0].volumes.clone();

        dev.set_mute(ChannelId::Input(0), true).unwrap();
        assert!(dev.inputs()[0].mute);
        assert_eq!(dev.inputs()[0].volumes, before, "muting keeps the fader");

        dev.set_mute(ChannelId::Input(0), false).unwrap();
        assert!(!dev.inputs()[0].mute);
        assert_eq!(
            dev.inputs()[0].volumes,
            before,
            "unmuting restores the fader, not zero"
        );
    }

    #[test]
    fn ucx_solo_rewrites_sends_without_moving_the_fader() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_playback_volume(1, 0, 0, 0.5).unwrap();
        let fader = dev.playbacks()[2].volumes[0];
        assert!(fader > 0.0);

        let dsp = ucx::output_pair_dsp(0).unwrap() as u8;
        let reg = ucx::matrix_reg(dsp, Source::Playback(dev.playbacks()[2].id));
        writes.lock().unwrap().clear();

        dev.set_playback_solo(0, 0, true).unwrap();
        assert_eq!(
            dev.playbacks()[2].volumes[0],
            fader,
            "solo must not move the non-soloed fader"
        );
        assert!(
            writes.lock().unwrap().iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg && *value == 0))
            }),
            "soloing another playback pair writes a zero send"
        );

        writes.lock().unwrap().clear();
        dev.set_playback_solo(0, 0, false).unwrap();
        assert_eq!(
            dev.playbacks()[2].volumes[0],
            fader,
            "unsolo must not move the fader"
        );
        assert!(
            writes.lock().unwrap().iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg && *value != 0))
            }),
            "unsolo restores the non-soloed send"
        );
    }

    #[test]
    fn ucx_solo_is_scoped_to_one_submix() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_playback_volume(1, 0, 0, 0.5).unwrap();
        dev.set_playback_volume(1, 0, 1, 0.6).unwrap();
        let pair0 = ucx::output_pair_dsp(0).unwrap() as u8;
        let pair1 = ucx::output_pair_dsp(1).unwrap() as u8;
        let reg0 = ucx::matrix_reg(pair0, Source::Playback(dev.playbacks()[2].id));
        let reg1 = ucx::matrix_reg(pair1, Source::Playback(dev.playbacks()[2].id));
        writes.lock().unwrap().clear();

        dev.set_solo_at(ChannelId::Playback(0), 0, true).unwrap();
        assert!(dev.solo_at(ChannelId::Playback(0), 0).unwrap());
        assert!(!dev.solo_at(ChannelId::Playback(0), 1).unwrap());
        let written = writes.lock().unwrap().clone();
        assert!(
            written.iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg0 && *value == 0))
            }),
            "solo silences the other source in its submix"
        );
        assert!(
            !written.iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg1 && *value == 0))
            }),
            "solo leaves the other submix alone"
        );

        writes.lock().unwrap().clear();
        dev.set_solo_at(ChannelId::Playback(0), 0, false).unwrap();
        assert!(
            writes.lock().unwrap().iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg0 && *value != 0))
            }),
            "unsolo restores the submix send"
        );
    }

    #[test]
    fn ucx_cell_mute_silences_only_the_addressed_submix_block() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_playback_volume(1, 0, 0, 0.5).unwrap();
        dev.set_playback_volume(1, 0, 1, 0.6).unwrap();
        let channel = ChannelId::Playback(2);
        let block0 = dev.matrix_blocks_for_pair(0)[0];
        let block1 = dev.matrix_blocks_for_pair(1)[0];
        assert_ne!(dev.cell_gain(channel, block0).unwrap_or(0.0), 0.0);
        assert_ne!(dev.cell_gain(channel, block1).unwrap_or(0.0), 0.0);
        let reg0 = ucx::matrix_reg(block0 as u8, Source::Playback(dev.playbacks()[2].id));
        let reg1 = ucx::matrix_reg(block1 as u8, Source::Playback(dev.playbacks()[2].id));
        writes.lock().unwrap().clear();

        dev.set_cell_mute(channel, block0, true).unwrap();
        assert!(dev.cell_muted(channel, block0).unwrap());
        let sent = writes.lock().unwrap().clone();
        assert!(
            sent.iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg0 && *value == 0))
            }),
            "the muted submix block writes a zero send"
        );
        assert!(
            !sent.iter().any(|w| {
                matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg1 && *value == 0))
            }),
            "another submix keeps its send"
        );
        assert_ne!(
            dev.cell_gain(channel, block0).unwrap_or(0.0),
            0.0,
            "the stored cell level is kept"
        );

        writes.lock().unwrap().clear();
        dev.set_cell_mute(channel, block0, false).unwrap();
        assert!(!dev.cell_muted(channel, block0).unwrap());
        assert!(writes.lock().unwrap().iter().any(|w| {
            matches!(w, Write::Words(v) if v.iter().any(|(a, value)| *a == reg0 && *value != 0))
        }));
    }

    #[test]
    fn ucx_input_mute_writes_nn00() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_mute(ChannelId::Input(0), true).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x0000, 1)])));
        writes.lock().unwrap().clear();
        dev.set_mute(ChannelId::Input(0), false).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Words(vec![(0x0000, 0)])));
    }

    #[test]
    fn ucx_stereo_mode_registers_are_written_on_split() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_input_pair_linked(1, false).unwrap();
        dev.set_output_linked(1, false).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x0202, 0)])));
        assert!(w.contains(&Write::Words(vec![(0x0302, 0)])));
        assert!(w.contains(&Write::Words(vec![(0x1204, 0)])));
        assert!(w.contains(&Write::Words(vec![(0x1304, 0)])));
    }

    #[test]
    fn ucx_linked_input_fader_preserves_the_channel_difference() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_input_volume(0, 0, 0, 0.1).unwrap();
        dev.set_input_volume(0, 1, 0, 0.5).unwrap();
        dev.set_input_pair_linked(0, true).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.1).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.5).abs() < 1e-6);

        dev.set_input_volume(0, 0, 0, 0.25).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.05).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn ucx_input_link_copies_fx_eq_and_dynamics() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_channel_fx_send(ChannelId::Input(0), -30.0).unwrap();
        dev.set_channel_fx_send(ChannelId::Input(1), -10.0).unwrap();

        let mut eq = InputEq::default();
        eq.enabled = true;
        eq.low_cut_enabled = true;
        eq.low_cut_freq_hz = 120;
        eq.low_cut_slope_db_oct = 18;
        eq.bands[0].band_type = EqBandType::Bell;
        eq.bands[0].gain_db = 4.0;
        eq.bands[0].freq_hz = 250;
        eq.bands[0].q = 1.4;
        dev.apply_input_eq(0, &eq).unwrap();

        let dynamics = Dynamics {
            on: true,
            gain_db: 3.0,
            attack_ms: 20,
            release_ms: 400,
            comp_threshold_db: -24.0,
            comp_ratio: 2.5,
            exp_threshold_db: -40.0,
            exp_ratio: 1.8,
            auto_level: true,
            auto_max_gain_db: 9.0,
            auto_headroom_db: 6.0,
            auto_rise_s: 2.0,
        };
        dev.set_dynamics(ChannelId::Input(0), &dynamics).unwrap();

        // The bands the test EQ never set carried the host alias
        // Off; applying it normalized them to Bell (the register
        // encoding of the alias), and the link copy carries that.
        eq.bands[1].band_type = EqBandType::Bell;
        eq.bands[2].band_type = EqBandType::Bell;
        dev.set_input_pair_linked(0, true).unwrap();
        assert_eq!(dev.inputs()[1].fx_send_db, -30.0);
        assert_eq!(dev.inputs()[1].eq, Some(eq));
        assert_eq!(dev.inputs()[1].dynamics, Some(dynamics));
    }

    #[test]
    fn ucx_output_link_copies_fx_eq_and_dynamics() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_output_linked(1, false).unwrap();

        let mut eq = InputEq::default();
        eq.enabled = true;
        eq.low_cut_enabled = true;
        eq.low_cut_freq_hz = 80;
        eq.low_cut_slope_db_oct = 12;
        eq.bands[2].band_type = EqBandType::HighShelf;
        eq.bands[2].gain_db = -3.0;
        eq.bands[2].freq_hz = 6_000;
        eq.bands[2].q = 0.9;
        dev.set_output_eq(2, &eq).unwrap();

        let dynamics = Dynamics {
            on: true,
            gain_db: -2.0,
            attack_ms: 30,
            release_ms: 500,
            comp_threshold_db: -18.0,
            comp_ratio: 3.0,
            exp_threshold_db: -45.0,
            exp_ratio: 2.0,
            auto_level: false,
            auto_max_gain_db: 6.0,
            auto_headroom_db: 6.0,
            auto_rise_s: 5.0,
        };
        dev.set_dynamics(ChannelId::Output(2), &dynamics).unwrap();
        dev.set_fx_return(2, -12.0).unwrap();

        dev.set_output_linked(1, true).unwrap();
        assert_eq!(dev.outputs()[3].eq, Some(eq));
        assert_eq!(dev.outputs()[3].dynamics, Some(dynamics));
        assert_eq!(dev.outputs()[3].fx_return_db, -12.0);
    }

    #[test]
    fn ucx_input_link_derives_balance_from_the_split_levels() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_input_volume(0, 0, 0, 0.1).unwrap();
        dev.set_input_volume(0, 1, 0, 0.5).unwrap();
        dev.set_input_pair_linked(0, true).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.1).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.5).abs() < 1e-6);

        dev.set_input_balance(0, 0, -32).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.34).abs() < 1e-6);
    }

    #[test]
    fn ucx_input_balance_survives_a_zero_fader() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_input_volume(0, 0, 0, 0.0).unwrap();
        dev.set_input_balance(0, 0, -50).unwrap();
        let block = dev.matrix_blocks_for_pair(0)[0];
        assert_eq!(
            dev.pair_block_balance(ChannelId::Input(0), block),
            Some(-50)
        );

        dev.set_input_volume(0, 0, 0, 0.5).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn ucx_output_link_keeps_the_even_fader_and_balance() {
        let (mut dev, _writes) = open(Model::Ucx);
        let left = ChannelId::Output(2);
        let right = ChannelId::Output(3);

        // A linked pair at 0.8 and balance -40.
        dev.set_output_volume(1, 0, 0.8).unwrap();
        dev.set_pan(left, 0, -40).unwrap();

        // Splitting keeps the linked volume on both mono members and keeps
        // the balance as its own leaf on both.  The balance is not flattened
        // into unequal channel volumes.
        dev.set_output_linked(1, false).unwrap();
        assert!((dev.volume(left, 0).unwrap() - 0.8).abs() < 1e-6);
        assert!((dev.volume(right, 0).unwrap() - 0.8).abs() < 1e-6);
        assert_eq!(dev.outputs()[2].balance, -40);
        assert_eq!(dev.outputs()[3].balance, -40);

        // The even mono member is authoritative.  The odd is louder and
        // points the other way; the join must keep the even values.
        dev.set_output_volume(1, 0, 0.3).unwrap();
        dev.set_output_volume(1, 1, 0.6).unwrap();
        dev.set_pan(left, 0, 50).unwrap();
        dev.set_pan(right, 0, -50).unwrap();
        dev.set_output_linked(1, true).unwrap();
        assert!((dev.volume(left, 0).unwrap() - 0.3).abs() < 1e-6);
        assert!((dev.volume(right, 0).unwrap() - 0.3).abs() < 1e-6);
        assert_eq!(dev.pan(left, 0).unwrap(), 50);
        assert_eq!(dev.outputs()[2].balance, 50);
        assert_eq!(dev.outputs()[3].balance, 50);

        // The next split reveals the joined values on both members.
        dev.set_output_linked(1, false).unwrap();
        assert!((dev.volume(left, 0).unwrap() - 0.3).abs() < 1e-6);
        assert!((dev.volume(right, 0).unwrap() - 0.3).abs() < 1e-6);
        assert_eq!(dev.outputs()[2].balance, 50);
        assert_eq!(dev.outputs()[3].balance, 50);
    }

    #[test]
    fn ucx_split_balance_write_keeps_the_other_mono_channel() {
        let (mut dev, _writes) = open(Model::Ucx);
        let left = ChannelId::Output(0);
        let right = ChannelId::Output(1);

        dev.set_output_linked(0, false).unwrap();
        dev.set_pan(left, 0, 25).unwrap();
        assert_eq!(dev.outputs()[0].balance, 25);
        assert_eq!(dev.outputs()[1].balance, 0);
        dev.set_pan(right, 0, -25).unwrap();
        assert_eq!(dev.outputs()[0].balance, 25);
        assert_eq!(dev.outputs()[1].balance, -25);
    }

    #[test]
    fn ucx_output_relink_centres_playback_balance_and_folds_to_geometric_mean() {
        let (mut dev, _writes) = open(Model::Ucx);
        let pb_left = ChannelId::Playback(0);
        let pb_right = ChannelId::Playback(1);

        dev.set_playback_volume(0, 0, 0, 0.5).unwrap();
        dev.set_output_linked(0, false).unwrap();
        let blocks = dev.matrix_blocks_for_pair(0);
        dev.set_matrix_cell(pb_left, blocks[0], 0.8).unwrap();
        dev.set_matrix_cell(pb_right, blocks[1], 0.4).unwrap();

        dev.set_output_linked(0, true).unwrap();

        let expected = (0.8f32 * 0.4).sqrt();
        assert!((dev.volume(pb_left, 0).unwrap() - expected).abs() < 1e-5);
        assert!((dev.volume(pb_right, 0).unwrap() - expected).abs() < 1e-5);
        for block in blocks {
            assert_eq!(dev.pair_block_balance(pb_left, block), Some(0));
            assert_eq!(dev.pair_block_balance(pb_right, block), Some(0));
        }
        assert!((dev.matrix_cell(pb_left, blocks[0]).unwrap() - expected).abs() < 1e-5);
        assert!((dev.matrix_cell(pb_right, blocks[1]).unwrap() - expected).abs() < 1e-5);
    }

    #[test]
    fn ucx_output_relink_centres_input_balance_and_folds_to_geometric_mean() {
        let (mut dev, _writes) = open(Model::Ucx);
        let in_left = ChannelId::Input(4);
        let in_right = ChannelId::Input(5);

        dev.set_input_volume(2, 0, 0, 0.5).unwrap();
        dev.set_output_linked(0, false).unwrap();
        let blocks = dev.matrix_blocks_for_pair(0);
        dev.set_matrix_cell(in_left, blocks[0], 0.8).unwrap();
        dev.set_matrix_cell(in_right, blocks[1], 0.4).unwrap();

        dev.set_output_linked(0, true).unwrap();

        let expected = (0.8f32 * 0.4).sqrt();
        assert!((dev.volume(in_left, 0).unwrap() - expected).abs() < 1e-5);
        assert!((dev.volume(in_right, 0).unwrap() - expected).abs() < 1e-5);
        for block in blocks {
            assert_eq!(dev.pair_block_balance(in_left, block), Some(0));
            assert_eq!(dev.pair_block_balance(in_right, block), Some(0));
        }
        assert!((dev.matrix_cell(in_left, blocks[0]).unwrap() - expected).abs() < 1e-5);
        assert!((dev.matrix_cell(in_right, blocks[1]).unwrap() - expected).abs() < 1e-5);
    }

    #[test]
    fn ucx_output_relink_centres_balance_even_at_a_zero_fader() {
        let (mut dev, _writes) = open(Model::Ucx);
        let pb_left = ChannelId::Playback(0);
        let pb_right = ChannelId::Playback(1);

        dev.set_playback_volume(0, 0, 0, 0.0).unwrap();
        dev.set_output_linked(0, false).unwrap();
        let blocks = dev.matrix_blocks_for_pair(0);
        dev.set_matrix_cell(pb_left, blocks[0], 0.0).unwrap();
        dev.set_matrix_cell(pb_right, blocks[1], 0.0).unwrap();
        dev.set_output_linked(0, true).unwrap();

        assert_eq!(dev.pair_block_balance(pb_left, blocks[0]), Some(0));
        assert_eq!(dev.pair_block_balance(pb_right, blocks[1]), Some(0));
    }

    #[test]
    fn uc_output_link_round_trip_keeps_the_derived_balance() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_output_linked(0, false).unwrap();
        dev.set_output_volume(0, 0, 0.2).unwrap();
        dev.set_output_volume(0, 1, 0.8).unwrap();
        dev.set_output_linked(0, true).unwrap();
        assert_eq!(dev.pan(ChannelId::Output(0), 0).unwrap(), 75);
        assert!((dev.volume(ChannelId::Output(0), 0).unwrap() - 0.2).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Output(1), 0).unwrap() - 0.8).abs() < 1e-6);
        dev.set_output_linked(0, false).unwrap();
        assert!((dev.volume(ChannelId::Output(0), 0).unwrap() - 0.2).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Output(1), 0).unwrap() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn ucx_fx_blocks_and_return_write_their_registers() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut reverb = Reverb::default();
        reverb.on = true;
        reverb.pre_delay_ms = 120;
        reverb.volume_db = -6.0;
        let mut echo = Echo::default();
        echo.on = true;
        echo.delay_ms = 660;
        echo.feedback = 40;
        writes.lock().unwrap().clear();
        dev.set_reverb(&reverb).unwrap();
        dev.set_echo(&echo).unwrap();
        dev.set_fx_return(2, -12.0).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![
            (0x3c00, 1),
            (0x3c01, crate::presets::algorithm_leaf_to_wire(reverb.kind) as u16),
            (0x3c02, 120),
            (0x3c03, reverb.low_cut_hz),
            (0x3c04, (reverb.room_scale * 100.0).round() as u16),
            (0x3c05, reverb.attack_ms),
            (0x3c06, reverb.hold_ms),
            (0x3c07, reverb.release_ms),
            (0x3c08, reverb.high_cut_hz),
            (0x3c09, reverb.reverb_time_ds),
            (0x3c0a, reverb.high_damp_hz),
            (0x3c0b, reverb.smoothness as u16),
            (0x3c0c, (-60i16) as u16),
            (0x3c0d, reverb.width.round() as u16),
        ])));
        assert!(w.contains(&Write::Words(vec![
            (0x3c20, 1),
            (0x3c21, 1),
            (0x3c22, 66),
            (0x3c23, 40),
            (0x3c24, 0),
            (0x3c25, (-100i16) as u16),
            (0x3c26, 100),
        ])));
        assert!(w.contains(&Write::Words(vec![(0x1203, (-120i16) as u16)])));
        assert_eq!(dev.outputs()[2].fx_return_db, -12.0);
        assert_eq!(dev.settings().reverb, Some(reverb));
        assert_eq!(dev.settings().echo, Some(echo));
    }

    #[test]
    fn ucx_legacy_dsp_writes_reverb_type_unpermuted() {
        let (mut dev, writes) = open(Model::Ucx);
        // DSP SW 23 (dump word 0x3f00 = 0x1700): legacy generation.
        dev.state_words.insert(0x3f00, 0x1700);
        assert!(!dev.reverb_fifteen_name());
        let mut reverb = Reverb::default();
        reverb.kind = 4; // Envelope leaf; wire 12 in the current generation.
        writes.lock().unwrap().clear();
        dev.set_reverb(&reverb).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.iter().any(|write| matches!(write, Write::Words(words) if words.contains(&(0x3c01, 4)))));
        }
        // DSP SW 25 flips the same leaf to wire 12.
        dev.state_words.insert(0x3f00, 0x1900);
        assert!(dev.reverb_fifteen_name());
        writes.lock().unwrap().clear();
        dev.set_reverb(&reverb).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.iter().any(|write| matches!(write, Write::Words(words) if words.contains(&(0x3c01, 12)))));
    }

    #[test]
    fn factory_defaults_are_straight_playback() {
        for model in [Model::Uc, Model::Ucx] {
            let (dev, _writes) = open(model);
            for input in dev.inputs() {
                assert!(
                    input.volumes.iter().all(|volume| *volume == 0.0),
                    "{model:?} input {:?} starts unrouted",
                    input.name
                );
            }
            let order = dev.output_order();
            for (idx, playback) in dev.playbacks().iter().enumerate() {
                let pair = idx / 2;
                let target = order.get(pair).copied().unwrap_or(pair);
                for (output, volume) in playback.volumes.iter().enumerate() {
                    let expected = if output == target { 1.0 } else { 0.0 };
                    assert!(
                        (*volume - expected).abs() < 1e-6,
                        "{model:?} playback {} output {output}: {volume} != {expected}",
                        playback.name
                    );
                }
            }
        }
    }

    #[test]
    fn uc_input_matrix_uses_display_columns() {
        let (mut dev, writes) = open(Model::Uc);
        // Matrix column 0 is AN1/2, which is raw UC block 0.  Hard-left pan
        // keeps the mono equal-power law from splitting the value.
        dev.set_pan(ChannelId::Input(0), 0, -100).unwrap();
        dev.set_volume(ChannelId::Input(0), 0, 0.5).unwrap();
        let w = writes.lock().unwrap();
        let (value, index) = uc::matrix_word(0.5, 0);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, value, index)));
    }

    #[test]
    fn uc_digital_input_fader_writes_its_parity_cell() {
        let (mut dev, writes) = open(Model::Uc);
        // i5 is a mono input.  Its fader writes source 4 into the selected
        // output pair; it does not write the i6 source.
        dev.set_input_pair_linked(2, false).unwrap();
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Input(4), 0, 0.5).unwrap();
        let w = writes.lock().unwrap();
        let uses_source = |source: u16| {
            w.iter().any(|x| {
                matches!(
                    x,
                    Write::Vendor(protocol::req::MIXER, _, index)
                        if (index & 0x3fff) == source
                )
            })
        };
        // A mono input writes its own source 4; it must not touch source 5.
        assert!(uses_source(4));
        assert!(!uses_source(5));
        assert!(!uses_source(36 + 5));
    }

    #[test]
    fn uc_digital_input_stereo_fader_writes_both_channels() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_input_pair_linked(2, true).unwrap();
        dev.set_volume(ChannelId::Input(4), 0, 0.5).unwrap();
        let right = dev.inputs()[5].volumes[0];
        let w = writes.lock().unwrap();
        let (left_value, left_index) = uc::matrix_word(0.5, 4);
        let (right_value, right_index) = uc::matrix_word(right, 41);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, left_value, left_index)));
        assert!(w.contains(&Write::Vendor(
            protocol::req::MIXER,
            right_value,
            right_index
        )));
    }

    #[test]
    fn uc_input_width_rewrites_the_pair_matrix() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(1), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();

        dev.set_channel_width(ChannelId::Input(0), 0.0).unwrap();

        let mixed = uc::matrix_word(0.5, 2 * 36);
        let mixed_r = uc::matrix_word(0.5, 2 * 36 + 1);
        let mixed_lr = uc::matrix_word(0.5, 3 * 36);
        let mixed_rr = uc::matrix_word(0.5, 3 * 36 + 1);
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed.0, mixed.1)));
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed_r.0, mixed_r.1)));
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed_lr.0, mixed_lr.1)));
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed_rr.0, mixed_rr.1)));
    }

    #[test]
    fn uc_playback_width_rewrites_the_pair_matrix() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_volume(ChannelId::Playback(0), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Playback(1), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();

        dev.set_channel_width(ChannelId::Playback(0), 0.0).unwrap();

        let mixed = uc::matrix_word(0.5, 2 * 36 + 18);
        let mixed_r = uc::matrix_word(0.5, 2 * 36 + 19);
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed.0, mixed.1)));
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, mixed_r.0, mixed_r.1)));
    }

    #[test]
    fn uc_ms_proc_writes_only_the_matrix() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_input_pair_linked(0, true).unwrap();
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        dev.set_volume(ChannelId::Input(1), 1, 1.0).unwrap();
        writes.lock().unwrap().clear();

        dev.set_input_ms_proc(0, true).unwrap();

        let w = writes.lock().unwrap();
        let (value, index) = uc::matrix_word(0.5, 2 * 36);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, value, index)));
        assert!(w.contains(&Write::Vendor(
            protocol::req::MIXER,
            uc::matrix_word(0.5, 2 * 36 + 1).0,
            uc::matrix_word(0.5, 2 * 36 + 1).1
        )));
        assert!(w.contains(&Write::Vendor(
            protocol::req::MIXER,
            uc::matrix_word(0.5, 3 * 36).0,
            uc::matrix_word(0.5, 3 * 36).1
        )));
        assert!(!w.iter().any(|x| matches!(x, Write::Words(_))));
    }

    #[test]
    fn iso_pitch_writes_one_target_family_dds_word() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.info.iso = true;
        dev.settings.sample_rate = 48_000;
        writes.lock().unwrap().clear();

        dev.write_pitch_clock(0.0).unwrap();
        {
            let w = writes.lock().unwrap();
            let dds: Vec<_> = w
                .iter()
                .filter(|x| matches!(x, Write::Vendor(protocol::req::DDS, ..)))
                .collect();
            assert_eq!(dds.len(), 1);
            assert!(dds.contains(&&Write::Vendor(protocol::req::DDS, 0x8235, 0x5502)));
        }

        writes.lock().unwrap().clear();
        dev.write_pitch_clock(5.0).unwrap();
        let w = writes.lock().unwrap();
        let dds: Vec<_> = w
            .iter()
            .filter(|x| matches!(x, Write::Vendor(protocol::req::DDS, ..)))
            .collect();
        assert_eq!(dds.len(), 1);
        assert!(dds.contains(&&Write::Vendor(protocol::req::DDS, 0x7c02, 0x0802)));
    }

    #[test]
    fn uc_pitch_writes_the_four_dds_words() {
        let (mut dev, writes) = open(Model::Uc);
        writes.lock().unwrap().clear();

        dev.set_pitch(0.0).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0xc350, 0x0000)));
            assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0x8db9, 0x2d01)));
            assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0x8235, 0x5502)));
            assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0x7d00, 0x0003)));
        }

        writes.lock().unwrap().clear();
        dev.set_pitch(5.0).unwrap();
        let w = writes.lock().unwrap();
        // The 44.1 kHz word from the verified pitch capture.
        assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0x86f9, 0x8101)));
        assert_eq!(dev.settings().pitch_percent, 5.0);
    }

    #[test]
    fn write_pitch_clock_moves_the_clock_without_the_saved_setting() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_pitch(1.5).unwrap();
        assert_eq!(dev.settings().pitch_percent, 1.5);
        writes.lock().unwrap().clear();
        // The convenience path forces the nominal clock; the saved pro pitch
        // is preserved so it returns on the Device path.
        dev.write_pitch_clock(0.0).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0xc350, 0x0000)));
        assert!(w.contains(&Write::Vendor(protocol::req::DDS, 0x8235, 0x5502)));
        assert_eq!(dev.settings().pitch_percent, 1.5);
    }

    #[test]
    fn uc_scene_apply_adopts_pitch_without_writing_the_clock() {
        let (mut dev, writes) = open(Model::Uc);
        let mut scene = dev.capture_scene();
        scene.settings.pitch_percent = 1.5;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        // The scene's pitch is adopted into the model, but the pitch clock is
        // owned by the host's rate-follow-mode reconcile, not the scene apply:
        // a non-zero pitch written into a timer graph drains the ring.
        assert_eq!(dev.settings().pitch_percent, 1.5);
        let w = writes.lock().unwrap();
        assert_eq!(
            w.iter()
                .filter(|x| matches!(x, Write::Vendor(protocol::req::DDS, ..)))
                .count(),
            0
        );
    }

    #[test]
    fn uc_meter_page_drives_input_playback_and_output_levels() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // AN1 at -30 dBFS: linear 16-bit peak, level = 32768 * 10^(-30/20).
        let an = (protocol::UC_LINEAR_16_FULL_SCALE * 10f32.powf(-30.0 / 20.0)) as u32;
        bytes[108..112].copy_from_slice(&(an << 16).to_le_bytes());
        // S/PDIF left at -20 dBFS: linear peak in bits 8..30.
        let dig = (protocol::UC_DIGITAL_FULL_SCALE * 10f32.powf(-20.0 / 20.0)) as u32;
        bytes[140..144].copy_from_slice(&(dig << 8).to_le_bytes());
        // Playback 1 peak at -6.02 dBFS: half scale in the upper halfword.
        bytes[180..184].copy_from_slice(&0x3fff0000u32.to_le_bytes());
        // Output AN1 record: low word OVR, high word linear Peak.  Peak
        // 0x7fff is 0 dBFS; the OVR word is the no-over filler.
        bytes[252..256].copy_from_slice(&0x7fff0000u32.to_le_bytes());
        let packet = UcMeterPacket::parse(&bytes).expect("meter page");
        dev.uc_meters.apply(&packet);

        // Playback RMS is on the flag page; 0.5012^2 * 32768 ~= 8233.
        let mut rms_bytes = [0u8; UcMeterPacket::LEN];
        rms_bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        rms_bytes[150..152].copy_from_slice(&8233u16.to_le_bytes());
        let rms = UcRmsPacket::parse(&rms_bytes).expect("rms page");
        dev.uc_meters.apply_rms(&rms);

        let inputs = dev.meters().expect("UC input meters");
        assert!((inputs[0] - 0.0316).abs() < 0.003, "AN1 at -30 dBFS");
        assert!(
            (inputs[8] - 0.1).abs() < 0.002,
            "S/PDIF L at -20 dBFS, got {:?}",
            inputs
        );
        let playback = dev.playback_meters().expect("UC playback meters");
        assert!(
            (playback[0] - 0.5012).abs() < 0.02,
            "playback 1 RMS at -6.0 dBFS"
        );
        let outputs = dev
            .output_peaks_internal(true)
            .expect("UC output peak line");
        assert!(
            (outputs[0] - 32767.0 / 32768.0).abs() < 1e-6,
            "AN1 out peak at 0 dBFS, got {:?}",
            outputs
        );
        // Channels 0..3 use the flag-page bank; the empty bank reads
        // silence.  Channels 4..17 use the data-page header.
        let bars = dev.output_meters_internal(true).expect("UC output bars");
        assert_eq!(bars[0], 0.0, "AN1 out without flag RMS reads silence");
        // OVR is the low word of the same record and does not change the
        // Peak level.  The high byte is the event and the low byte is the
        // full-scale-sample count.
        let mut bytes2 = bytes;
        bytes2[256..260].copy_from_slice(&0x7fffff2fu32.to_le_bytes());
        let packet2 = UcMeterPacket::parse(&bytes2).expect("meter page");
        dev.uc_meters.apply(&packet2);
        let over = dev.output_peaks_internal(true).expect("UC over meters");
        assert!(
            (over[1] - 32767.0 / 32768.0).abs() < 1e-6,
            "Peak stays at 0 dBFS"
        );
        assert!(dev.output_ovr().unwrap()[1]);
    }

    #[test]
    fn uc_counter_over_db_matches_the_sine_staircase() {
        // Verified run/over pairs (sine staircase, docs/work).
        for (run, over) in [(4u8, 0.05f32), (8, 0.25), (11, 0.50), (13, 0.75), (15, 1.0)] {
            let db = protocol::uc_counter_over_db(run)
                .unwrap_or_else(|| panic!("run {run} must resolve"));
            assert!((db - over).abs() < 1e-6, "run {run}: {db} vs {over}");
        }
        // A reading between two table points interpolates: run 9 sits a
        // third of the way from 8 (0.25) to 11 (0.50 dB).
        let db = protocol::uc_counter_over_db(9).unwrap();
        assert!((db - (0.25 + 0.25 / 3.0)).abs() < 1e-6);
        // Under the first table point (inside the LED gate) no over value
        // resolves; the carry state holds the last known value instead.
        assert!(protocol::uc_counter_over_db(2).is_none());
        assert!(protocol::uc_counter_over_db(0).is_none());
        assert!(protocol::uc_counter_over_db(0xff).is_none());
    }

    #[test]
    fn uc_output_over_levels_follow_the_counter() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Record bytes, little-endian: [count, 0xff event, peak bytes].
        // Output channel 0 carries run 8 with the saturated peak; the bar
        // value is the verified sine inverse for 0.25 dB.
        bytes[252..256].copy_from_slice(&0x7fffff08u32.to_le_bytes());
        let run = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&run);
        let over = dev.output_over_levels(true).expect("UC over levels");
        assert_eq!(over[0], Some(10f32.powf(0.25 / 20.0)), "run 8 = +0.25 dB");
        // A row without over stays clear.
        assert_eq!(over[4], None);
        // The playback record reads the same counter law.
        bytes[180..184].copy_from_slice(&0x7fffff0bu32.to_le_bytes());
        let run = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&run);
        let over = dev.playback_over_levels().expect("UC playback over");
        assert_eq!(over[0], Some(10f32.powf(0.50 / 20.0)), "run 11 = +0.5 dB");
        // The carry state (0xff) falls back to the row's written fader and
        // matrix state; with no route set the bar holds the last known
        // value (one, zero dBFS).
        bytes[252..256].copy_from_slice(&0x7fffffffu32.to_le_bytes());
        let run = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&run);
        let over = dev.output_over_levels(true).expect("UC over levels");
        assert_eq!(over[0], Some(1.0), "carry state holds 0 dBFS at least");
        // Below the LED gate the band stays clear.
        bytes[252..256].copy_from_slice(&0x7fffff02u32.to_le_bytes());
        let run = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&run);
        let over = dev.output_over_levels(true).expect("UC over levels");
        assert_eq!(over[0], None, "run 2 stays under the OVR gate");
    }

    #[test]
    fn uc_output_peak_word_is_linear_16_bit() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Output channel 6 is Phones 7, the left of pair 3 (Out 7/8).  The
        // record starts at word 138: the low word is OVR (`0x0100`, no
        // over), the high word is Peak 80.
        bytes[276..278].copy_from_slice(&0x0100u16.to_le_bytes());
        bytes[278..280].copy_from_slice(&80u16.to_le_bytes());
        let packet = UcMeterPacket::parse(&bytes).expect("meter page");
        dev.uc_meters.apply(&packet);

        // The record's Peak word is the peak line's device feed for all
        // eighteen outputs, independent of the truncated RMS bank.
        let peaks = dev
            .output_peaks_internal(true)
            .expect("UC output peak line");
        assert!((peaks[6] - 80.0 / 32768.0).abs() < 1e-6);
        assert!(!dev.output_ovr().unwrap()[6]);
    }

    #[test]
    fn uc_playback_peak_and_rms_are_separate_pages() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Half-scale playback peak; the lower halfword is the separate OVR.
        bytes[180..184].copy_from_slice(&0x3fff0000u32.to_le_bytes());
        let packet = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&packet);
        let peaks = dev.playback_peaks().expect("UC playback peaks");
        assert!((peaks[0] - 0.5).abs() < 1e-3);

        // The flag page carries RMS, not peak.  8192 is half-scale RMS power.
        let mut flag = [0u8; UcMeterPacket::LEN];
        flag[4..8].copy_from_slice(&1u32.to_le_bytes());
        flag[150..152].copy_from_slice(&8192u16.to_le_bytes());
        let rms = UcRmsPacket::parse(&flag).expect("flag page");
        dev.uc_meters.apply_rms(&rms);
        assert!((dev.playback_meters().expect("UC playback RMS")[0] - 0.5).abs() < 1e-3);
        assert!((dev.playback_peaks().expect("held peak")[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn uc_input_rms_falls_back_to_peak_without_a_power_word() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        bytes[108..112].copy_from_slice(&(1036u32 << 16).to_le_bytes());
        let packet = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&packet);
        let bars = dev.input_rms_meters().expect("UC input RMS");
        assert!(
            (bars[0] - 1036.0 / 32768.0 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4,
            "zero power word falls back to peak/sqrt(2), got {}",
            bars[0]
        );
    }

    #[test]
    fn uc_input_rms_bank_reads_the_flag_page() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut flag = [0u8; UcMeterPacket::LEN];
        flag[4..8].copy_from_slice(&1u32.to_le_bytes());
        flag[(3 + 4 * 4) * 2..(3 + 4 * 4) * 2 + 2].copy_from_slice(&1098u16.to_le_bytes());
        flag[(3 + 4 * 8) * 2..(3 + 4 * 8) * 2 + 2].copy_from_slice(&159u16.to_le_bytes());
        let rms = UcRmsPacket::parse(&flag).expect("flag page");
        dev.uc_meters.apply_rms(&rms);
        let inputs = dev.input_rms_meters().expect("UC input RMS");
        assert!((inputs[4] - 0.1831).abs() < 0.001, "AN5 RMS");
        assert!((inputs[8] - 0.0696).abs() < 0.001, "S/PDIF L RMS");
        assert_eq!(inputs[5], 0.0);
    }

    #[test]
    fn uc_input_ovr_reads_the_data_page_fields() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut bytes = [0u8; UcMeterPacket::LEN];
        bytes[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // AN1 analog: high halfword 0x7fff, low halfword 0xff04.
        bytes[108..112].copy_from_slice(&0x7fffff04u32.to_le_bytes());
        // S/PDIF L: saturated level and a full-scale count in the low byte.
        bytes[140..144].copy_from_slice(&0x7fffffcfu32.to_le_bytes());
        let packet = UcMeterPacket::parse(&bytes).expect("data page");
        dev.uc_meters.apply(&packet);
        let ovr = dev.input_ovr().expect("UC input OVR");
        assert!(ovr[0], "AN1 analog over event");
        assert!(ovr[8], "S/PDIF L digital over count");
        assert!(!ovr[1], "AN2 silent");
    }

    #[test]
    fn uc_output_rms_uses_flag_and_header_banks() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut flag = [0u8; UcMeterPacket::LEN];
        flag[4..8].copy_from_slice(&1u32.to_le_bytes());
        for (i, word) in [8192u16, 4096u16, 2048u16, 1024u16].iter().enumerate() {
            let off = (147 + 4 * i) * 2;
            flag[off..off + 2].copy_from_slice(&word.to_le_bytes());
        }
        let rms = UcRmsPacket::parse(&flag).expect("flag page");
        dev.uc_meters.apply_rms(&rms);

        let mut data = [0u8; UcMeterPacket::LEN];
        data[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Keep the page a meter page while the header carries the output
        // RMS.  AN5 left/right = 0.5/0.25 RMS power; AN6 0.125/0.0625.
        data[0..4].copy_from_slice(&0x2000_0000u32.to_le_bytes());
        data[8..12].copy_from_slice(&0x0800_0000u32.to_le_bytes());
        data[16..20].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        data[24..28].copy_from_slice(&0x0080_0000u32.to_le_bytes());
        data[252..256].copy_from_slice(&0x0100_0000u32.to_le_bytes());
        // The header words are valid only when the matching output peak
        // record is at least as high.
        for channel in 4..8 {
            let off = 252 + 4 * channel;
            data[off..off + 4].copy_from_slice(&0x7fff_0000u32.to_le_bytes());
        }
        let packet = UcMeterPacket::parse(&data).expect("data page");
        dev.uc_meters.apply(&packet);
        // The device output words are already post-fader.  Moving the row
        // fader must not scale the meter a second time.
        dev.set_volume(ChannelId::Output(4), 0, 0.5).unwrap();
        dev.set_volume(ChannelId::Output(5), 0, 0.5).unwrap();
        let bars = dev.output_meters_internal(true).expect("UC output bars");
        assert!((bars[0] - 0.5).abs() < 1e-3, "AN1 flag RMS {:?}", bars);
        assert!((bars[4] - 0.5).abs() < 1e-3, "output 4 header RMS");
        assert!((bars[5] - 0.25).abs() < 1e-3, "output 5 header RMS");
        assert!((bars[6] - 0.125).abs() < 1e-3, "output 6 header RMS");
        assert!((bars[7] - 0.0625).abs() < 1e-3, "output 7 header RMS");
    }

    #[test]
    fn uc_header_rms_rejects_status_values() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut data = [0u8; UcMeterPacket::LEN];
        data[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Channel 4: RMS 0.5 with a full-scale peak, a valid word.
        data[0..4].copy_from_slice(&0x2000_0000u32.to_le_bytes());
        data[268..272].copy_from_slice(&0x7fff_0000u32.to_le_bytes());
        // Channel 5: RMS 0.5 with no peak, a status-like word.
        data[8..12].copy_from_slice(&0x2000_0000u32.to_le_bytes());
        // Channel 6: small status word with no peak.
        data[16..20].copy_from_slice(&3u32.to_le_bytes());
        let packet = UcMeterPacket::parse(&data).expect("data page");
        dev.uc_meters.apply(&packet);
        let bars = dev.output_meters_internal(true).expect("output bars");
        assert!((bars[4] - 0.5).abs() < 1e-3, "valid header word {:?}", bars);
        assert_eq!(bars[5], 0.0, "reject header word without a peak");
        assert_eq!(bars[6], 0.0, "reject small status word");
    }

    #[test]
    fn uc_playback_matrix_uses_display_columns() {
        let (mut dev, writes) = open(Model::Uc);
        // Matrix column 1 is AN3/4; playback 1 left = source 18, raw block 2.
        dev.set_volume(ChannelId::Playback(0), 1, 0.5).unwrap();
        let w = writes.lock().unwrap();
        let (value, index) = uc::matrix_word(0.5, 2 * 36 + 18);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, value, index)));
    }

    #[test]
    fn uc_output_meters_do_not_reapply_the_row_fader() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut data = [0u8; UcMeterPacket::LEN];
        data[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // AN5 output record: low OVR 0, high peak 0x4000 = -6.02 dBFS.
        data[268..272].copy_from_slice(&0x4000_0000u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        dev.set_volume(ChannelId::Output(4), 0, 0.5).unwrap();
        let raw = dev.output_peaks_internal(false).expect("raw peak line");
        assert!((raw[4] - 0.5).abs() < 1e-6, "raw AN5 peak {raw:?}");
        let post = dev.output_peaks_internal(true).expect("post peak line");
        assert!((post[4] - 0.5).abs() < 1e-6, "post AN5 peak {post:?}");

        dev.set_mute(ChannelId::Output(4), true).unwrap();
        let muted = dev.output_peaks_internal(true).expect("muted peak line");
        assert_eq!(muted[4], 0.0);
    }

    #[test]
    fn uc_meter_record_replace_hold_release() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut data = [0u8; UcMeterPacket::LEN];
        data[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // Output Phones 7 (record 42): linear 16-bit peak, -20 dBFS.
        data[276..280].copy_from_slice(&0x0ccd0000u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        let high = dev
            .output_peaks_internal(true)
            .expect("UC output peak line")[6];
        // A lower record replaces the level; else the VU freezes at the max.
        // -40 dBFS is level 0x0148 on the same linear scale.
        data[276..280].copy_from_slice(&0x01480000u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        let low = dev
            .output_peaks_internal(true)
            .expect("UC output peak line")[6];
        assert!(
            low < high * 0.5,
            "a lower record must replace, got high {high} low {low}"
        );
        // A zero record is silence and releases the channel.  Keep another
        // record non-zero so the page still parses (a page whose whole
        // record region reads zero is a filler page).
        data[276..280].copy_from_slice(&0u32.to_le_bytes());
        data[108 + 4 * 30..112 + 4 * 30].copy_from_slice(&1u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        let silent = dev
            .output_peaks_internal(true)
            .expect("UC output peak line")[6];
        assert_eq!(silent, 0.0, "record zero releases the channel");

        // Analog input records use the linear 16-bit scale too.  AN1 at
        // -30 dBFS is level 1036.
        let mut an = [0u8; UcMeterPacket::LEN];
        an[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        an[108..112].copy_from_slice(&(1036u32 << 16).to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&an).expect("data page"));
        let settled = dev.meters().expect("UC input meters")[0];
        assert!(settled > 0.0, "a valid analog record gives a level");
        // A zero analog record is silence and releases.
        an[108..112].copy_from_slice(&0u32.to_le_bytes());
        an[108 + 120..112 + 120].copy_from_slice(&1u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&an).expect("data page"));
        let silent = dev.meters().expect("UC input meters")[0];
        assert_eq!(silent, 0.0, "record zero releases the channel");
    }

    #[test]
    fn uc_digital_input_record_replaces_and_holds_past_a_filler() {
        let (mut dev, _writes) = open(Model::Uc);
        let mut data = [0u8; UcMeterPacket::LEN];
        data[4..8].copy_from_slice(&0x1fffu32.to_le_bytes());
        // S/PDIF L at -20 dBFS: linear peak in bits 8..30.
        data[140..144].copy_from_slice(&0x0ccd0000u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        let level = dev.meters().expect("UC input meters")[8];
        assert!(
            (level - 0.1).abs() < 1e-3,
            "S/PDIF at -20 dBFS, got {level}"
        );
        // A record page always co-publishes other channels' records; keep
        // one outside the S/PDIF bank so page validity does not hinge on
        // this record going to a no-data filler.
        data[228..232].copy_from_slice(&1u32.to_le_bytes());
        // The 0x1fff filler is no data, not a level: hold the last value.
        data[140..144].copy_from_slice(&0x00001fffu32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        assert_eq!(
            dev.meters().expect("UC input meters")[8],
            level,
            "filler must hold the last level"
        );
        // A zero record is silence and releases.
        data[140..144].copy_from_slice(&0u32.to_le_bytes());
        data[108 + 120..112 + 120].copy_from_slice(&1u32.to_le_bytes());
        dev.uc_meters
            .apply(&UcMeterPacket::parse(&data).expect("data page"));
        assert_eq!(dev.meters().expect("UC input meters")[8], 0.0);
    }

    #[test]
    fn phones_routings_stay_in_their_own_column() {
        // Desk report: Phones is Out 7/8, and moving playback 1/2's fader
        // must not paint a value into Out 1/2.  Pair 3 is Out 7/8.  Start
        // from a clean matrix so the channel model's placeholder levels do
        // not count as routings.
        let (mut dev, _writes) = open(Model::Uc);
        dev.clear_all_routings();
        dev.set_matrix_cell(ChannelId::Playback(0), 6, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Playback(1), 7, 1.0).unwrap();

        assert!(dev.matrix_cell_routed(ChannelId::Playback(0), 3));
        assert!(!dev.matrix_cell_routed(ChannelId::Playback(0), 0));
        assert!(
            dev.matrix_cell(ChannelId::Playback(0), 0).is_none(),
            "Out 1 does not show playback 1"
        );
        assert!(
            dev.matrix_cell(ChannelId::Playback(0), 1).is_none(),
            "Out 2 does not show playback 1"
        );

        // A level on another pair is a routing there, and only there.
        dev.set_matrix_cell(ChannelId::Playback(0), 0, 1.0).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 0), Some(1.0));
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 6), Some(1.0));
    }

    #[test]
    fn a_linked_pair_cell_writes_both_sides() {
        // Matrix semantics (GUI spec 8.1): a linked output pair is one
        // routing across two channels, so a pair-level edit must leave both
        // cells with the level -- not just the side that was dragged.
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_matrix_cell(ChannelId::Input(0), 6, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Input(0), 7, 1.0).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(1.0));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 7), Some(1.0));

        // Lowering the pair updates both cells.
        dev.set_matrix_cell(ChannelId::Input(0), 6, 0.5).unwrap();
        dev.set_matrix_cell(ChannelId::Input(0), 7, 0.5).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(0.5));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 7), Some(0.5));
    }

    #[test]
    fn an_output_master_always_has_a_level() {
        // The Outputs row is a master volume: it must never be reported as
        // "no routing", whatever the routing test says about sources.
        let (dev, _writes) = open(Model::Uc);
        let volume = dev.outputs()[6].volume;
        assert!(volume > 0.0, "phones master has a level");
    }

    #[test]
    fn a_routing_exists_only_while_it_has_a_level() {
        // GUI spec 8.1.1: a routing exists while its level is above -inf.
        // Turning the fader to the bottom removes it.
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_matrix_cell(ChannelId::Input(0), 6, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Input(1), 7, 1.0).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(1.0));

        // Bottom out: the routing disappears and the cell has no level.
        dev.set_matrix_cell(ChannelId::Input(0), 6, 0.0).unwrap();
        assert!(
            !dev.matrix_cell_routed(ChannelId::Input(0), 3)
                || dev.matrix_cell(ChannelId::Input(1), 7).is_some(),
            "the left side alone has no level"
        );
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), None);

        // Raising it again re-creates the routing.
        dev.set_matrix_cell(ChannelId::Input(0), 6, 0.5).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(0.5));
    }

    #[test]
    fn a_channel_fader_at_minus_inf_removes_its_routing() {
        // The mixer fader edits the pair send level.  Bottoming it out is a
        // routing removal, exactly like dragging a Matrix cell down (GUI
        // spec 8.1.1).
        let (mut dev, _writes) = open(Model::Uc);
        dev.clear_all_routings();
        dev.set_pan(ChannelId::Input(0), 3, -100).unwrap();
        dev.set_volume(ChannelId::Input(0), 3, 1.0).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.routed_pairs_for(ChannelId::Input(0)), vec![3]);

        dev.set_volume(ChannelId::Input(0), 3, 0.0).unwrap();
        assert!(!dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert!(dev.routed_pairs_for(ChannelId::Input(0)).is_empty());
        assert!(dev.matrix_cell(ChannelId::Input(0), 6).is_none());

        // Raising the fader creates the routing again.
        dev.set_volume(ChannelId::Input(0), 3, 0.5).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(0.5));
    }

    #[test]
    fn a_muted_channel_keeps_its_routings() {
        // Mute silences the device sends and leaves the stored level alone,
        // so the routing stays visible and unmuting restores the same cell.
        let (mut dev, _writes) = open(Model::Uc);
        dev.clear_all_routings();
        dev.set_pan(ChannelId::Input(0), 3, -100).unwrap();
        dev.set_volume(ChannelId::Input(0), 3, 1.0).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(1.0));

        dev.set_mute(ChannelId::Input(0), true).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(1.0));

        dev.set_mute(ChannelId::Input(0), false).unwrap();
        assert!(dev.matrix_cell_routed(ChannelId::Input(0), 3));
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), Some(1.0));
    }

    #[test]
    fn a_cell_reads_only_for_its_own_routed_pair() {
        // Submix semantics: moving a source fader may only change the
        // column of the routing it edits.
        let (mut dev, _writes) = open(Model::Uc);
        dev.clear_all_routings();
        dev.set_matrix_cell(ChannelId::Input(0), 6, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Input(1), 7, 1.0).unwrap();
        for pair in 0..9 {
            if pair == 3 {
                continue;
            }
            assert!(
                dev.matrix_cell(ChannelId::Playback(0), pair * 2).is_none(),
                "pair {pair} has no playback 1 routing"
            );
        }
        assert_eq!(dev.routed_pairs_for(ChannelId::Input(0)), vec![3]);
        assert!(dev.routed_pairs_for(ChannelId::Playback(0)).is_empty());
    }

    #[test]
    fn routing_survives_alongside_a_second_destination() {
        // TotalMix keeps an independent gain per routing; two destinations
        // for one source are two routed pairs.
        let (mut dev, _writes) = open(Model::Uc);
        dev.clear_all_routings();
        dev.set_matrix_cell(ChannelId::Playback(0), 6, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Playback(0), 0, 0.5).unwrap();
        assert_eq!(dev.routed_pairs_for(ChannelId::Playback(0)), vec![0, 3]);
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 0), Some(0.5));
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 6), Some(1.0));
    }

    #[test]
    fn uc_playback_pan_attenuates_the_matching_side() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_volume(ChannelId::Playback(0), 2, 1.0).unwrap();
        dev.set_volume(ChannelId::Playback(1), 2, 1.0).unwrap();
        // No clear: the right cell already holds 1.0 from the volume
        // writes, and the dirty flush suppresses unchanged cells.
        dev.set_pan(ChannelId::Playback(0), 2, 50).unwrap();

        let (left_value, left_index) = uc::matrix_word(0.5, 4 * 36 + 18);
        let (right_value, right_index) = uc::matrix_word(1.0, 5 * 36 + 19);
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, left_value, left_index)));
        assert!(w.contains(&Write::Vendor(
            protocol::req::MIXER,
            right_value,
            right_index
        )));
        assert_eq!(dev.pan(ChannelId::Playback(0), 2).unwrap(), 50);
        assert_eq!(dev.pan(ChannelId::Playback(1), 2).unwrap(), 50);
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 4), Some(0.5));
        assert_eq!(dev.matrix_cell(ChannelId::Playback(1), 5), Some(1.0));
    }

    #[test]
    fn uc_output_balance_uses_unequal_levels_and_a_fader_preserves_it() {
        let (mut dev, writes) = open(Model::Uc);
        // Output pair 4 = SPDIF 9/10 in the hardware order.
        dev.set_output_volume(4, 0, 1.0).unwrap();
        writes.lock().unwrap().clear();
        dev.set_pan(ChannelId::Output(8), 0, 50).unwrap();

        assert_eq!(dev.pan(ChannelId::Output(8), 0).unwrap(), 50);
        assert!((dev.outputs()[8].volume - 0.5).abs() < 1e-6);
        assert!((dev.outputs()[9].volume - 1.0).abs() < 1e-6);

        let left_encoder = uc::encoder_channel(8, dev.output_order()).unwrap() as u16;
        let right_encoder = uc::encoder_channel(9, dev.output_order()).unwrap() as u16;
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(
            protocol::req::PGA,
            uc::output_attenuation(0.5) as u16,
            left_encoder
        )));
        assert!(w.contains(&Write::Vendor(
            protocol::req::PGA,
            uc::output_attenuation(1.0) as u16,
            right_encoder
        )));
        drop(w);

        // The linked fader moves both sides by the same dB offset, so the
        // balance survives a fader drag.
        writes.lock().unwrap().clear();
        dev.set_output_volume(4, 0, 0.5).unwrap();
        assert!((dev.outputs()[8].volume - 0.25).abs() < 1e-6);
        assert!((dev.outputs()[9].volume - 0.5).abs() < 1e-6);
        assert_eq!(dev.pan(ChannelId::Output(8), 0).unwrap(), 50);
    }

    #[test]
    fn uc_phase_is_supported_even_though_protocol_features_is_false() {
        let (dev, _writes) = open(Model::Uc);
        assert!(!dev.protocol_features());
        assert!(dev.phase_supported());
    }

    #[test]
    fn uc_phase_writes_the_phase_request_per_input() {
        let (mut dev, writes) = open(Model::Uc);
        for (idx, on_index, off_index) in [
            (0, 0xc000u16, 0x4000u16),
            (1, 0xc025, 0x4025),
            (2, 0xc026, 0x4026),
            (3, 0xc027, 0x4027),
        ] {
            writes.lock().unwrap().clear();
            dev.set_phase(idx, true).unwrap();
            assert!(writes.lock().unwrap().contains(&Write::Vendor(
                protocol::req::PHASE,
                0xfea9,
                on_index
            )));
            assert!(dev.inputs()[idx].phase);

            writes.lock().unwrap().clear();
            dev.set_phase(idx, false).unwrap();
            assert!(writes.lock().unwrap().contains(&Write::Vendor(
                protocol::req::PHASE,
                0x0156,
                off_index
            )));
            assert!(!dev.inputs()[idx].phase);
        }
    }

    #[test]
    fn uc_output_phase_complements_the_output_block_cells() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_pan(ChannelId::Input(0), 3, -100).unwrap();
        dev.set_volume(ChannelId::Input(0), 3, 1.0).unwrap();
        writes.lock().unwrap().clear();

        dev.set_output_phase(6, true).unwrap();
        let (value, index) = uc::matrix_word(1.0, 6 * 36);
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::MIXER,
            !value,
            index
        )));
        assert!(dev.outputs()[6].phase_l);

        writes.lock().unwrap().clear();
        dev.set_output_phase(6, false).unwrap();
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::MIXER,
            value,
            index
        )));
        assert!(!dev.outputs()[6].phase_l);
    }

    #[test]
    fn uc_fader_after_phase_does_not_negate_the_matrix_level() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_pan(ChannelId::Input(0), 0, -100).unwrap();
        dev.set_phase(0, true).unwrap();
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Input(0), 0, 1.0).unwrap();
        let (value, index) = uc::matrix_word(1.0, 0);
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::MIXER,
            value,
            index
        )));
    }

    #[test]
    fn uc_matrix_cell_writes_one_mono_side() {
        let (mut dev, writes) = open(Model::Uc);
        // Playback 1 (source 18) into AN4 (block 3), the side its stereo
        // pair does not normally reach.
        dev.set_volume(ChannelId::Playback(0), 1, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Playback(0), 3, 0.5).unwrap();
        let (value, index) = uc::matrix_word(0.5, 3 * 36 + 18);
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::MIXER,
            value,
            index
        )));
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 3), Some(0.5));
        // The pair model is untouched for the off-side cell.
        assert_eq!(dev.volume(ChannelId::Playback(0), 1).unwrap(), 1.0);
    }

    #[test]
    fn uc_matrix_natural_cell_updates_the_pair_model() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_matrix_cell(ChannelId::Playback(0), 2, 0.25)
            .unwrap();
        assert_eq!(dev.volume(ChannelId::Playback(0), 1).unwrap(), 0.25);
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 2), Some(0.25));
    }

    #[test]
    fn ucx_matrix_cell_writes_one_mono_side() {
        let (mut dev, writes) = open(Model::Ucx);
        // Playback 1 into AN4: the side its stereo pair does not normally
        // reach.  Block 3 is AN4 in the UCX DSP/output order.
        dev.set_matrix_cell(ChannelId::Playback(0), 3, 0.5).unwrap();
        let reg = ucx::matrix_reg(3, Source::Playback(0));
        let value = ucx::matrix_gain(0.5);
        assert!(writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Words(words) if words.contains(&(reg, value)))));
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 3), Some(0.5));
        // The pair model is untouched for the off-side cell.
        assert_eq!(dev.volume(ChannelId::Playback(0), 1).unwrap(), 1.0);
    }

    #[test]
    fn ucx_matrix_natural_cell_updates_the_pair_model() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_matrix_cell(ChannelId::Playback(0), 2, 0.25)
            .unwrap();
        // Block 2 is AN3, display pair 1; the UCX model stores it as
        // internal pair 2.
        assert_eq!(dev.volume(ChannelId::Playback(0), 2).unwrap(), 0.25);
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 2), Some(0.25));
    }

    #[test]
    fn ucx_input_fader_and_matrix_cell_reach_plus_six_db() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_pan(ChannelId::Input(0), 0, -100).unwrap();
        writes.lock().unwrap().clear();
        dev.set_volume(ChannelId::Input(0), 0, 2.0).unwrap();
        assert_eq!(dev.volume(ChannelId::Input(0), 0).unwrap(), 2.0);
        let dsp = ucx::output_pair_dsp(0).unwrap();
        let reg = ucx::matrix_reg(dsp as u8, Source::Input(0));
        let value = ucx::matrix_gain((2.0 * dev.trim_gain(ChannelId::Input(0))) as f64);
        assert!(writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Words(words) if words.contains(&(reg, value)))));

        dev.set_matrix_cell(ChannelId::Playback(0), 3, 2.0).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 3), Some(2.0));
    }

    #[test]
    fn ucx_scene_carries_and_applies_off_side_matrix_cells() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_matrix_cell(ChannelId::Playback(0), 3, 0.5).unwrap();
        let scene = dev.capture_scene();
        assert_eq!(scene.matrix_overrides.len(), 1);
        let cell = scene.matrix_overrides[0];
        assert_eq!((cell.source, cell.block), (18, 3));
        assert!((cell.gain - 0.5).abs() < 1e-6);

        let (mut fresh, _writes) = open(Model::Ucx);
        fresh.apply_scene(&scene).unwrap();
        assert_eq!(fresh.matrix_cell(ChannelId::Playback(0), 3), Some(0.5));
    }

    #[test]
    fn ucx_pair_fader_clears_off_side_matrix_cells() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_matrix_cell(ChannelId::Playback(0), 3, 0.5).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 3), Some(0.5));
        dev.set_volume(ChannelId::Playback(0), 2, 0.25).unwrap();
        // The off side of the pair carries no level: the cell is empty.
        assert_eq!(dev.matrix_cell(ChannelId::Playback(0), 3), None);
    }

    #[test]
    fn uc_mono_input_cell_is_independent_and_cleared_by_pan() {
        let (mut dev, _writes) = open(Model::Uc);
        // AN1 is mono: its pair value is split by the equal-power pan law,
        // so a centred 1.0 send is 1/sqrt(2) on each side.  A mono-cell
        // edit changes only the addressed side.
        let side = std::f32::consts::FRAC_1_SQRT_2;
        dev.set_volume(ChannelId::Input(0), 1, 1.0).unwrap();
        dev.set_matrix_cell(ChannelId::Input(0), 2, 0.5).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 2), Some(0.5));
        assert!((dev.matrix_cell(ChannelId::Input(0), 3).unwrap() - side).abs() < 1e-6);
        // Moving the pan/volume returns both sides to the pair model.
        dev.set_volume(ChannelId::Input(0), 1, 0.8).unwrap();
        assert!((dev.matrix_cell(ChannelId::Input(0), 2).unwrap() - 0.8 * side).abs() < 1e-6);
        assert!((dev.matrix_cell(ChannelId::Input(0), 3).unwrap() - 0.8 * side).abs() < 1e-6);
    }

    #[test]
    fn uc_loopback_follows_the_output_pair_link() {
        let (mut dev, writes) = open(Model::Uc);
        // Outputs default to linked: AN3 loopback moves the AN3/4 pair,
        // which under the numeric-ascending order is indices 4/5.
        dev.set_loopback_channel(4, true).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 4)));
            assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 5)));
        }
        assert!(dev.outputs()[4].loopback);
        assert!(dev.outputs()[5].loopback);

        // Split AN3/4: loopback then applies to AN3 only.  Clear the
        // inherited AN4 loopback first so the per-channel write is visible.
        dev.set_output_linked(2, false).unwrap();
        dev.set_loopback_channel(5, false).unwrap();
        writes.lock().unwrap().clear();
        dev.set_loopback_channel(4, true).unwrap();
        {
            let w = writes.lock().unwrap();
            assert!(w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 4)));
            assert!(!w.contains(&Write::Vendor(protocol::req::LOOPBACK, 1, 5)));
        }
        assert!(dev.outputs()[4].loopback);
        assert!(!dev.outputs()[5].loopback);
    }

    #[test]
    fn uc_dim_affects_an_unlinked_speaker_b_only_when_linked() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.5).unwrap();
        dev.set_output_volume(2, 0, 0.5).unwrap();
        let main_before = dev.outputs()[2].volume;
        let b_before = dev.outputs()[4].volume;

        dev.set_dim_with(true, -20.0).unwrap();
        assert!(dev.outputs()[2].volume < main_before);
        assert!((dev.outputs()[4].volume - b_before).abs() < 1e-6);
        dev.set_dim(false).unwrap();

        dev.set_speaker_b_linked(true).unwrap();
        let linked_b = dev.outputs()[4].volume;
        dev.set_dim_with(true, -20.0).unwrap();
        assert!(dev.outputs()[2].volume < main_before);
        assert!(dev.outputs()[4].volume < linked_b);
        dev.set_dim(false).unwrap();
        assert!((dev.outputs()[4].volume - linked_b).abs() < 1e-6);
    }

    #[test]
    fn uc_external_input_replaces_main_only() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        let main_block = uc::matrix_block(2, dev.output_order());
        let b_block = uc::matrix_block(4, dev.output_order());

        writes.lock().unwrap().clear();
        dev.set_external_input(true, Some(0), 0.0).unwrap();
        assert!(dev.settings().external_input);
        let w = writes.lock().unwrap();
        let touched = |block: usize| {
            w.iter().any(|write| {
                matches!(write, Write::Vendor(protocol::req::MIXER, _, idx)
                    if ((*idx & 0x3fff) as usize / 36) == block)
            })
        };
        assert!(touched(main_block), "External Input must replace Main Out");
        assert!(
            !touched(b_block),
            "External Input must leave Speaker B alone"
        );
    }

    #[test]
    fn uc_speaker_b_mutes_the_inactive_pair() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.5).unwrap();
        dev.set_output_volume(2, 0, 0.5).unwrap();
        let main_before = (dev.outputs()[2].volume, dev.outputs()[3].volume);
        let b_before = (dev.outputs()[4].volume, dev.outputs()[5].volume);

        dev.set_speaker_b(true).unwrap();
        assert!(dev.settings().speaker_b);
        assert!(dev.outputs()[2].mute);
        assert!(dev.outputs()[3].mute);
        assert!(!dev.outputs()[4].mute);
        assert!(!dev.outputs()[5].mute);
        assert!((dev.outputs()[4].volume - b_before.0).abs() < 1e-6);
        assert!((dev.outputs()[5].volume - b_before.1).abs() < 1e-6);

        dev.set_speaker_b(false).unwrap();
        assert!(!dev.settings().speaker_b);
        assert!(!dev.outputs()[2].mute);
        assert!(!dev.outputs()[3].mute);
        assert!(dev.outputs()[4].mute);
        assert!(dev.outputs()[5].mute);
        assert!((dev.outputs()[2].volume - main_before.0).abs() < 1e-6);
        assert!((dev.outputs()[3].volume - main_before.1).abs() < 1e-6);
        assert!((dev.outputs()[4].volume - b_before.0).abs() < 1e-6);
        assert!((dev.outputs()[5].volume - b_before.1).abs() < 1e-6);
    }

    #[test]
    fn uc_clearing_speaker_b_while_active_restores_main() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.set_output_volume(1, 0, 0.5).unwrap();
        let main_before = (dev.outputs()[2].volume, dev.outputs()[3].volume);
        dev.set_speaker_b(true).unwrap();
        assert!(dev.outputs()[2].mute);

        dev.set_main_out_b(None).unwrap();
        assert!(!dev.settings().speaker_b);
        assert!(!dev.outputs()[2].mute);
        assert!(!dev.outputs()[3].mute);
        assert!((dev.outputs()[2].volume - main_before.0).abs() < 1e-6);
        assert!((dev.outputs()[3].volume - main_before.1).abs() < 1e-6);
    }

    #[test]
    fn linked_recall_reaches_speaker_b_while_main_is_muted() {
        for model in [Model::Uc, Model::Ucx] {
            let (mut dev, _writes) = open(model);
            dev.set_main_out(Some(1)).unwrap();
            dev.set_main_out_b(Some(2)).unwrap();
            dev.set_speaker_b(true).unwrap();
            dev.set_speaker_b_linked(true).unwrap();
            dev.set_main_recall(-10.0).unwrap();
            let level = db_to_linear(-10.0);
            assert!((dev.outputs()[4].volume - level).abs() < 1e-6);
            assert!((dev.outputs()[5].volume - level).abs() < 1e-6);
        }
    }

    #[test]
    fn mono_follows_speaker_b_switching() {
        for model in [Model::Uc, Model::Ucx] {
            let (mut dev, _writes) = open(model);
            dev.set_main_out(Some(1)).unwrap();
            dev.set_main_out_b(Some(2)).unwrap();
            dev.set_mono(true).unwrap();
            assert!(dev.settings().mono);
            dev.set_speaker_b(true).unwrap();
            assert!(dev.settings().speaker_b);
            assert!(dev.settings().mono, "Mono must remain active on Speaker B");
            dev.set_speaker_b(false).unwrap();
            assert!(!dev.settings().speaker_b);
            assert!(dev.settings().mono, "Mono must return to Main");
        }
    }

    #[test]
    fn uc_mono_sums_the_source_sides_into_the_active_pair() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_main_out(Some(2)).unwrap();
        dev.set_matrix_cell(ChannelId::Playback(0), 4, 0.1).unwrap();
        dev.set_matrix_cell(ChannelId::Playback(1), 5, 0.1).unwrap();
        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        let w = writes.lock().unwrap();
        // Each source keeps its own level and is fed to both sides; the
        // device sums the contributions of sources 18 and 19.
        let gain = 0.1 * Fireface::CONTROL_ROOM_MONO_SIDE_GAIN;
        let (value, index) = uc::matrix_word(gain, 4 * 36 + 18);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, value, index)));
        let (value, index) = uc::matrix_word(gain, 4 * 36 + 19);
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, value, index)));
    }

    #[test]
    fn uc_mono_rewrites_when_the_settings_flag_is_already_set() {
        // The GUI used to set `settings.mono` before calling the setter.
        // That must not suppress the first matrix rewrite.
        let (mut dev, writes) = open(Model::Uc);
        dev.set_main_out(Some(3)).unwrap(); // Phones 7/8
        dev.settings.mono = true;
        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        let w = writes.lock().unwrap();
        assert!(
            w.iter().any(|write| {
                matches!(write, Write::Vendor(protocol::req::MIXER, _, idx)
                    if matches!((*idx & 0x3fff) as usize / 36, 6 | 7))
            }),
            "Mono must rewrite the active Phones pair even with a stale flag"
        );
    }

    #[test]
    fn uc_mono_uses_the_active_speaker_b_pair() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_main_out(Some(1)).unwrap();
        dev.set_main_out_b(Some(2)).unwrap();
        dev.settings.speaker_b = true;
        let b_block = uc::matrix_block(4, dev.output_order());

        writes.lock().unwrap().clear();
        dev.set_mono(true).unwrap();
        assert!(dev.settings().mono);
        let w = writes.lock().unwrap();
        assert!(
            w.iter().any(|write| {
                matches!(write, Write::Vendor(protocol::req::MIXER, _, idx)
                    if ((*idx & 0x3fff) as usize / 36) == b_block)
            }),
            "Mono must follow the active Speaker B pair"
        );
    }

    #[test]
    fn uc_scene_carries_off_side_matrix_cells() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_matrix_cell(ChannelId::Playback(0), 3, 0.5).unwrap();
        let scene = dev.capture_scene();
        assert_eq!(scene.matrix_overrides.len(), 1);
        let cell = scene.matrix_overrides[0];
        assert_eq!((cell.source, cell.block), (18, 3));
        assert!((cell.gain - 0.5).abs() < 1e-6);
    }

    #[test]
    fn uc_scene_writes_the_full_matrix_and_masters() {
        let (mut dev, writes) = open(Model::Uc);
        let scene = dev.capture_scene();
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let w = writes.lock().unwrap();
        let mixer = w
            .iter()
            .filter(|x| matches!(x, Write::Vendor(protocol::req::MIXER, _, _)))
            .count();
        // 36 sources × 18 blocks, plus the 18 matrix masters: the same
        // 666-request connect write TotalMix performs.
        assert_eq!(mixer, 36 * 18 + 18);
        assert!(w.iter().any(|x| matches!(
            x,
            Write::Vendor(protocol::req::MIXER, _, idx)
                if (idx & 0x3fff) == uc::MIX_MASTER
        )));
    }

    #[test]
    fn uc_scene_connect_sequence_matches_totalmix() {
        let (mut dev, writes) = open(Model::Uc);
        let scene = dev.capture_scene();
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let w = writes.lock().unwrap();

        // TotalMix mixer push: 30 × 0x15, 18 × 0x1a, 666 × 0x12. The pitch
        // clock is not part of the connect write (it is owned by the host's
        // rate-follow-mode reconcile), so no DDS words follow the push.
        assert_eq!(w.len(), 714);
        for (i, write) in w[..30].iter().enumerate() {
            assert_eq!(*write, Write::Vendor(protocol::req::LOOPBACK, 0, i as u16));
        }

        // Outputs are numeric ascending, so the push walks them in reverse
        // hardware order: ADAT 7/8 (encoder 20/21, masters 1008/1009) first.
        assert_eq!(w[30], Write::Vendor(protocol::req::PGA, 6, 20));
        assert_eq!(w[31], Write::Vendor(protocol::req::PGA, 6, 21));
        assert_eq!(w[32], Write::Vendor(protocol::req::MIXER, 0x2000, 1008));
        assert_eq!(w[33], Write::Vendor(protocol::req::MIXER, 0x2000, 1009));
        // Input 1 is unrouted by default, so its cells are written at -inf;
        // the output masters above stay at unity.
        assert_eq!(w[34], Write::Vendor(protocol::req::MIXER, 0x0000, 576));
        assert_eq!(w[35], Write::Vendor(protocol::req::MIXER, 0x0000, 612));

        // Outputs are numeric ascending and written in reverse order, so
        // the final pair pushed is AN1/2 (encoder 4/5, masters 992/993).
        let first_pair = w.len() - 76;
        assert_eq!(w[first_pair], Write::Vendor(protocol::req::PGA, 6, 4));
        assert_eq!(w[first_pair + 1], Write::Vendor(protocol::req::PGA, 6, 5));
        assert_eq!(
            w[first_pair + 2],
            Write::Vendor(protocol::req::MIXER, 0x2000, 992)
        );
        assert_eq!(
            w[first_pair + 3],
            Write::Vendor(protocol::req::MIXER, 0x2000, 993)
        );
    }

    #[test]
    fn uc_output_volume_uses_the_encoder_channel() {
        let (mut dev, writes) = open(Model::Uc);
        // Outputs are numeric ascending: internal pair 0 is AN1/2, whose
        // UC encoder channels are 4/5.
        dev.set_output_volume(0, 0, 1.0).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::PGA, 6, 4)));
        // The 14-bit master must follow the front-panel code; outputs are
        // numeric ascending, so internal pair 0 is master blocks 0/1.
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, 0x2000, 992)));
        assert!(w.contains(&Write::Vendor(protocol::req::MIXER, 0x2000, 993)));
    }

    #[test]
    fn uc_output_volume_covers_the_full_hardware_range() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_volume(ChannelId::Output(0), 0, 2.0).unwrap();
        dev.set_volume(ChannelId::Output(0), 0, 0.1).unwrap();
        let w = writes.lock().unwrap();
        // +6 dB = raw 0, -20 dB = raw 26, both on the AN1/2 encoder (4).
        assert!(w.contains(&Write::Vendor(protocol::req::PGA, 0, 4)));
        assert!(w.contains(&Write::Vendor(protocol::req::PGA, 26, 4)));
    }

    #[test]
    fn uc_linked_pair_keeps_both_sides_through_silence() {
        let (mut dev, _writes) = open(Model::Uc);
        // Phones 7/8 with a deliberate balance: left 0.5, right 0.25.
        let (left, right) = (6, 7);
        dev.set_volume(ChannelId::Output(left), 0, 0.5).unwrap();
        dev.set_volume(ChannelId::Output(right), 0, 0.25).unwrap();
        // Fader to silence, then back to 0 dB.
        dev.set_output_volume(3, 0, 0.0).unwrap();
        assert_eq!(dev.outputs()[left].volume, 0.0);
        assert_eq!(dev.outputs()[right].volume, 0.0);
        dev.set_output_volume(3, 0, 1.0).unwrap();
        let l = dev.outputs()[left].volume;
        let r = dev.outputs()[right].volume;
        assert!(l > 0.0 && r > 0.0, "{l} {r}");
        assert!((l / r - 2.0).abs() < 1e-2, "{l} {r}");
    }

    #[test]
    fn uc_front_panel_output_volume_becomes_the_phones_fader() {
        let (mut dev, _writes) = open(Model::Uc);
        // Phones is encoder pair 3, channels 10/11, i.e. internal channels
        // 6/7 (Out 7/8).  Raw 0 = +6 dB.
        dev.uc_status_event(&[0, 0, 0x80, 10]);
        assert!((dev.outputs()[6].volume - 1.9953).abs() < 0.001);
        assert!((dev.outputs()[7].volume - 1.9953).abs() < 0.001);
        // Raw 6 = 0 dB on the left channel only.
        dev.uc_status_event(&[0, 0, 6, 10]);
        assert!((dev.outputs()[6].volume - 1.0).abs() < 1e-6);
        assert!((dev.outputs()[7].volume - 1.9953).abs() < 0.001);
        // Real PH frame for -20 dB: 00 00 9a 0a.  The low 7 bits are
        // the 6-dB-per-step attenuator code; bit 7 is the output type.
        dev.uc_status_event(&[0, 0, 0x9a, 10]);
        assert!((dev.outputs()[6].volume - 0.1).abs() < 0.001);
        assert!((dev.outputs()[7].volume - 0.1).abs() < 0.001);
    }

    #[test]
    fn uc_front_panel_one_side_updates_the_pair_balance() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.outputs_mut()[6].volume = 0.5;
        dev.outputs_mut()[7].volume = 0.25;
        // Left only: code 26 = -20 dB.
        dev.uc_status_event(&[0, 0, 0x1a, 10]);
        let expected =
            output_balance_from_volumes(dev.outputs()[6].volume, dev.outputs()[7].volume);
        assert_eq!(dev.outputs()[6].balance, expected);
        assert_eq!(dev.outputs()[7].balance, expected);

        // Linked: both sides receive the same level, so the balance is zero.
        dev.uc_status_event(&[0, 0, 0x9a, 10]);
        assert_eq!(dev.outputs()[6].balance, 0);
        assert_eq!(dev.outputs()[7].balance, 0);
    }

    #[test]
    fn uc_front_panel_event_with_byte3_bit7_is_decoded() {
        let (mut dev, _writes) = open(Model::Uc);
        let idx = uc::output_from_encoder(11, dev.output_order()).unwrap();
        let before = dev.outputs()[idx ^ 1].volume;
        // Captured front-panel Phones event.  Byte 3 bit 7 is set and must
        // not be mistaken for an output-latch marker.
        dev.uc_status_event(&[0x62, 0xe3, 0x2b, 0x8b]);
        assert!((dev.outputs()[idx].volume - uc::output_linear(0x2b)).abs() < 1e-6);
        assert!((dev.outputs()[idx ^ 1].volume - before).abs() < 1e-6);
    }

    #[test]
    fn an_unlinked_input_pair_keeps_independent_pans() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(2, false).unwrap();
        dev.set_pan(ChannelId::Input(4), 0, -100).unwrap();
        dev.set_pan(ChannelId::Input(5), 0, 100).unwrap();
        assert_eq!(dev.pan(ChannelId::Input(4), 0).unwrap(), -100);
        assert_eq!(dev.pan(ChannelId::Input(5), 0).unwrap(), 100);
    }

    #[test]
    fn uc_front_panel_input_event_with_byte3_bit7_is_decoded() {
        let (mut dev, _writes) = open(Model::Uc);
        // Captured i1 gain event: channel 0, 21 dB, byte 3 bit 7 set,
        // byte 2 bit 7 clear, so this is a mono command.
        let before = dev.inputs()[1].gain;
        dev.uc_status_event(&[0x9f, 0xb2, 0x15, 0x80]);
        assert_eq!(dev.inputs()[0].gain, Some(21));
        assert_eq!(dev.inputs()[1].gain, before);
    }

    #[test]
    fn uc_front_panel_input_event_uses_the_half_db_range_for_3_4() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.set_input_pair_linked(1, false).unwrap();
        // Channel 2 (i3), value 30, byte 3 bit 7 set.
        dev.uc_status_event(&[0, 0, 30, 0x82]);
        assert_eq!(dev.inputs()[2].gain, Some(30));
        assert_ne!(dev.inputs()[3].gain, Some(30));
    }

    #[test]
    fn uc_startup_suppression_ignores_queued_output_events() {
        let (mut dev, _writes) = open(Model::Uc);
        let before = dev.outputs()[6].volume;
        dev.suppress_front_panel_for(Duration::from_millis(50));
        // A front-panel move made while TotalControl was not running can arrive
        // after the connect write.  It must not replace the host scene.
        // Encoder channel 10 is the Phones left, internal output 6.
        dev.uc_status_event(&[0, 0, 0x9a, 10]);
        assert!((dev.outputs()[6].volume - before).abs() < 1e-6);
        std::thread::sleep(Duration::from_millis(60));
        dev.uc_status_event(&[0, 0, 0x9a, 10]);
        assert!((dev.outputs()[6].volume - 0.1).abs() < 0.001);
    }

    #[test]
    fn uc_front_panel_half_db_gain_is_preserved() {
        let (mut dev, _writes) = open(Model::Uc);
        dev.uc_status_event(&[0, 0, 3, 2]);
        assert_eq!(dev.inputs()[2].gain, Some(3));
    }

    #[test]
    fn uc_reference_and_options_use_the_windows_registers() {
        let (mut dev, writes) = open(Model::Uc);
        writes.lock().unwrap().clear();
        dev.set_line_in_ref(3).unwrap();
        dev.set_spdif_professional(true).unwrap();
        let w = writes.lock().unwrap();
        // Line In -10 dBV: bits 9:8 = 11, base 0x3000 -> 0x3780.
        assert!(w.contains(&Write::Vendor(protocol::req::LEVELS, 0x3780, 0x0fc0)));
        // Options word: SPDIF professional alone, wIndex 1487.  Bit 0 is
        // word clock termination, not a commit flag.
        assert!(w.contains(&Write::Vendor(protocol::req::SETTINGS, 0x0080, 1487)));
    }

    fn open_uc_with_settings(word: u32) -> (Fireface, Arc<Mutex<Vec<Write>>>) {
        let (t, writes) = MockTransport::new(Model::Uc);
        *t.settings.lock().unwrap() = Some(word);
        let info = t.info.clone();
        (Fireface::from_transport(Box::new(t), info).unwrap(), writes)
    }

    fn open_ucx_with_settings(word: u32) -> (Fireface, Arc<Mutex<Vec<Write>>>) {
        let (t, writes) = MockTransport::new(Model::Ucx);
        *t.settings.lock().unwrap() = Some(word);
        let info = t.info.clone();
        (Fireface::from_transport(Box::new(t), info).unwrap(), writes)
    }

    #[test]
    fn machine_bindings_match_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        // Phase, AutoSet and Record are atomic UCX input bool words.
        // The generic machine must emit the setter's exact frames and
        // land the same model state.
        for on in [true, false] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            dev.set_phase(3, on).unwrap();
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::Phase).expect("phase binding");
            machine
                .apply_binding(binding, ChannelId::Input(3), None, Scalar::Bool(on))
                .unwrap();
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[3].phase, machine.inputs()[3].phase);

            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            dev.set_autoset(1, on).unwrap();
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::AutoSet).expect("autoset binding");
            machine
                .apply_binding(binding, ChannelId::Input(1), None, Scalar::Bool(on))
                .unwrap();
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[1].autoset, machine.inputs()[1].autoset);

            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            dev.set_input_record(2, on).unwrap();
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::Record).expect("record binding");
            machine
                .apply_binding(binding, ChannelId::Input(2), None, Scalar::Bool(on))
                .unwrap();
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[2].record, machine.inputs()[2].record);
        }
    }

    #[test]
    fn machine_phantom_and_reference_match_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        // Phantom on inputs 0/1 (pair-aware), error path on input 2.
        for (idx, on) in [(0usize, true), (1, false), (2, true)] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            let setter_result = dev.set_input_phantom(idx, on);
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::Phantom).expect("phantom binding");
            let machine_result = machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Bool(on));
            assert_eq!(
                setter_result.is_err(),
                machine_result.is_err(),
                "phantom idx {idx} error parity"
            );
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[idx].phantom, machine.inputs()[idx].phantom);
        }
        // ReferenceLevel: writes NN08 only on inputs 2/3; model-only
        // elsewhere; unmapped codes fall back to the +4 dBu word.
        for (idx, raw) in [(2usize, 1u32), (3, 99), (0, 1)] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            dev.set_ref_level(idx, raw as u16).unwrap();
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding =
                ucx_input_binding(FieldId::ReferenceLevel).expect("reference binding");
            machine
                .apply_binding(binding, ChannelId::Input(idx), None, Scalar::Index(raw))
                .unwrap();
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[idx].ref_level, machine.inputs()[idx].ref_level);
            assert_eq!(dev.inputs()[idx].level, machine.inputs()[idx].level);
        }
    }

    #[test]
    fn machine_gain_and_fx_send_match_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        for (idx, gain) in [(0usize, 10u32), (3, 30), (5, 1)] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            let setter_result = dev.set_input_gain(idx, gain);
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::PreampGain).expect("gain binding");
            let machine_result =
                machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Index(gain));
            assert_eq!(setter_result.is_err(), machine_result.is_err());
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[idx].gain, machine.inputs()[idx].gain);
        }
        for (idx, db) in [(1usize, -6.5f32), (2, -400.0), (99, -1.0)] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            let setter_result = dev.set_channel_fx_send(ChannelId::Input(idx), db);
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::FxSend).expect("fx send binding");
            let machine_result =
                machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Number(db));
            assert_eq!(setter_result.is_err(), machine_result.is_err());
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            if idx < machine.inputs().len() {
                assert_eq!(dev.inputs()[idx].fx_send_db, machine.inputs()[idx].fx_send_db);
            }
        }
    }

    #[test]
    fn uc_machine_bindings_match_setter_frames() {
        use totalcontrol_protocol::{uc_input_binding, FieldId, Scalar};
        // Phase: the 0x18 form, error parity past input 3.
        for (idx, on) in [(0usize, true), (1, false), (3, true), (4, true)] {
            let (mut dev, writes) = open(Model::Uc);
            writes.lock().unwrap().clear();
            let setter_result = dev.set_phase(idx, on);
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Uc);
            machine_writes.lock().unwrap().clear();
            let binding = uc_input_binding(FieldId::Phase).expect("uc phase binding");
            let machine_result =
                machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Bool(on));
            assert_eq!(setter_result.is_err(), machine_result.is_err(), "phase idx {idx}");
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            if idx < 4 {
                assert_eq!(dev.inputs()[idx].phase, machine.inputs()[idx].phase);
            }
        }
        // Masked 0x17 switches: phantom (inputs 0/1), pad and instrument
        // (inputs 2/3), pair-aware through both paths.
        for (field, idx, on) in [
            (FieldId::Phantom, 0usize, true),
            (FieldId::Phantom, 1, false),
            (FieldId::Phantom, 2, true),
            (FieldId::Pad, 2, true),
            (FieldId::Pad, 3, false),
            (FieldId::Pad, 0, true),
            (FieldId::Instrument, 2, true),
            (FieldId::Instrument, 3, true),
            (FieldId::Instrument, 1, true),
        ] {
            let (mut dev, writes) = open(Model::Uc);
            writes.lock().unwrap().clear();
            let setter_result = match field {
                FieldId::Phantom => dev.set_input_phantom(idx, on),
                FieldId::Pad => dev.set_input_pad(idx, on),
                _ => dev.set_input_instrument(idx, on),
            };
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Uc);
            machine_writes.lock().unwrap().clear();
            let binding = uc_input_binding(field).expect("uc switch binding");
            let machine_result =
                machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Bool(on));
            assert_eq!(
                setter_result.is_err(),
                machine_result.is_err(),
                "{field:?} idx {idx} error parity"
            );
            assert_eq!(setter_writes, *machine_writes.lock().unwrap(), "{field:?} idx {idx}");
        }
        // ReferenceLevel: the UC binding is the line-in reference word
        // (bits 9:8 under mask 0x0fc0), mirroring set_line_in_ref.
        for code in [0u32, 1, 3] {
            let (mut dev, writes) = open(Model::Uc);
            writes.lock().unwrap().clear();
            dev.set_line_in_ref(code as u16).unwrap();
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Uc);
            machine_writes.lock().unwrap().clear();
            let binding = uc_input_binding(FieldId::ReferenceLevel).expect("uc reference binding");
            machine
                .apply_binding(binding, ChannelId::Input(0), None, Scalar::Index(code))
                .unwrap();
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.settings.line_in_ref, machine.settings.line_in_ref);
        }
        // PreampGain: the machine rewrites all four PGA words from the
        // model (driver flush law), unlike the single-word setter.
        let (mut machine, machine_writes) = open(Model::Uc);
        machine.set_input_gain(0, 10).unwrap();
        machine.set_input_gain(2, 12).unwrap();
        machine_writes.lock().unwrap().clear();
        let binding = uc_input_binding(FieldId::PreampGain).expect("uc preamp binding");
        machine
            .apply_binding(binding, ChannelId::Input(1), None, Scalar::Index(20))
            .unwrap();
        assert_eq!(
            *machine_writes.lock().unwrap(),
            vec![
                Write::Vendor(protocol::req::PGA, 10, 0),
                Write::Vendor(protocol::req::PGA, 20, 1),
                Write::Vendor(protocol::req::PGA, 12, 2),
                Write::Vendor(protocol::req::PGA, 0, 3),
            ]
        );
        assert_eq!(machine.inputs()[1].gain, Some(20));
        // Past the preamps the machine rejects without writing.
        machine_writes.lock().unwrap().clear();
        let rejected =
            machine.apply_binding(binding, ChannelId::Input(4), None, Scalar::Index(1));
        assert!(rejected.is_err());
        assert!(machine_writes.lock().unwrap().is_empty());
    }

    #[test]
    fn machine_eq_fields_match_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        // EqEnabled (bool), band freq, band gain, band type (code 1 =
        // LowShelf on band 1), low-cut slope (raw dB/oct index).
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_enabled(2, true).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::EqEnabled).unwrap(),
                ChannelId::Input(2),
                None,
                Scalar::Bool(true),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[2].eq, machine.inputs()[2].eq);

        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_band_freq(1, 0, 1000).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::EqBand1Freq).unwrap(),
                ChannelId::Input(1),
                None,
                Scalar::Number(1000.0),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[1].eq, machine.inputs()[1].eq);

        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_band_gain(4, 1, -6.0).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::EqBand2Gain).unwrap(),
                ChannelId::Input(4),
                None,
                Scalar::Number(-6.0),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[4].eq, machine.inputs()[4].eq);

        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_band_type(0, 0, EqBandType::LowShelf).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::EqBand1Type).unwrap(),
                ChannelId::Input(0),
                None,
                Scalar::Index(1),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[0].eq, machine.inputs()[0].eq);

        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_eq_low_cut_slope(3, 12).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::LowCutSlope).unwrap(),
                ChannelId::Input(3),
                None,
                Scalar::Index(12),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[3].eq, machine.inputs()[3].eq);
        assert_eq!(dev.input_settings[3], machine.input_settings[3]);
    }

    #[test]
    fn machine_dynamics_fields_match_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        // CompGain through the whole-struct setter vs the machine.
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        let mut dynamics = dev.inputs()[0].dynamics.expect("dynamics present");
        dynamics.gain_db = (-6.0f32).clamp(-30.0, 30.0);
        dev.set_dynamics(ChannelId::Input(0), &dynamics).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::CompGain).unwrap(),
                ChannelId::Input(0),
                None,
                Scalar::Number(-6.0),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[0].dynamics, machine.inputs()[0].dynamics);

        // DynamicsEnabled via the 0/1 number form the server sends.
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        let mut dynamics = dev.inputs()[1].dynamics.expect("dynamics present");
        dynamics.on = true;
        dev.set_dynamics(ChannelId::Input(1), &dynamics).unwrap();
        let setter_writes = writes.lock().unwrap().clone();
        let (mut machine, machine_writes) = open(Model::Ucx);
        machine_writes.lock().unwrap().clear();
        machine
            .apply_binding(
                ucx_input_binding(FieldId::DynamicsEnabled).unwrap(),
                ChannelId::Input(1),
                None,
                Scalar::Number(1.0),
            )
            .unwrap();
        assert_eq!(setter_writes, *machine_writes.lock().unwrap());
        assert_eq!(dev.inputs()[1].dynamics, machine.inputs()[1].dynamics);
    }

    #[test]
    fn machine_instrument_matches_setter_frames() {
        use totalcontrol_protocol::{ucx_input_binding, FieldId, Scalar};
        for (idx, on) in [(2usize, true), (3, false), (0, true)] {
            let (mut dev, writes) = open(Model::Ucx);
            writes.lock().unwrap().clear();
            let setter_result = dev.set_input_instrument(idx, on);
            let setter_writes = writes.lock().unwrap().clone();
            let (mut machine, machine_writes) = open(Model::Ucx);
            machine_writes.lock().unwrap().clear();
            let binding = ucx_input_binding(FieldId::Instrument).expect("instrument binding");
            let machine_result = machine.apply_binding(binding, ChannelId::Input(idx), None, Scalar::Bool(on));
            assert_eq!(setter_result.is_err(), machine_result.is_err());
            assert_eq!(setter_writes, *machine_writes.lock().unwrap());
            assert_eq!(dev.inputs()[idx].instrument, machine.inputs()[idx].instrument);
        }
    }

    #[test]
    fn uc_word_clock_termination_is_options_bit_0() {
        // Expected write sequence taken from RME's Windows driver capture
        // (firmware 138): Word In Termination on commits 0x0081 with SPDIF
        // professional set, off commits 0x0080; every option at its default
        // commits 0x0000. Asserted here through the mock transport.
        let (mut dev, writes) = open(Model::Uc);
        dev.info.firmware = 138;
        writes.lock().unwrap().clear();
        dev.set_word_clock_termination(true).unwrap();
        dev.set_spdif_professional(true).unwrap();
        dev.set_word_clock_termination(false).unwrap();
        dev.set_spdif_professional(false).unwrap();
        let w: Vec<_> = writes
            .lock()
            .unwrap()
            .iter()
            .filter_map(|x| match x {
                Write::Vendor(r, v, 1487) if *r == protocol::req::SETTINGS => Some(*v),
                _ => None,
            })
            .collect();
        assert_eq!(w, vec![0x0001, 0x0081, 0x0080, 0x0000]);
    }

    #[test]
    fn ucx_standalone_midi_gate_is_word_0x3d43() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_standalone_midi(true).unwrap();
        assert!(dev.settings().standalone_midi);
        dev.set_standalone_midi(false).unwrap();
        assert!(!dev.settings().standalone_midi);
        assert!(writes
            .lock()
            .unwrap()
            .iter()
            .any(|x| matches!(x, Write::Words(v) if v.contains(&(0x3d43, 1)))));
        assert!(writes
            .lock()
            .unwrap()
            .iter()
            .any(|x| matches!(x, Write::Words(v) if v.contains(&(0x3d43, 0)))));
        // The gate word stands on the UCX only.
        let (mut uc, _) = open(Model::Uc);
        assert!(uc.set_standalone_midi(true).is_err());
        assert!(!uc.settings().standalone_midi);
        // The live mirror word reads back into the model.
        dev.apply_ucx_state_word(0x3d43, 1);
        assert!(dev.settings().standalone_midi);
        dev.apply_ucx_state_word(0x3d43, 0);
        assert!(!dev.settings().standalone_midi);
    }

    #[test]
    fn uc_reads_word_clock_termination_at_open() {
        let (dev, _) = open_uc_with_settings(0x4a21);
        assert!(dev.settings.word_clock_termination);
        assert!(!dev.settings.spdif_professional);
        let (dev, _) = open_uc_with_settings(0x4aa0);
        assert!(!dev.settings.word_clock_termination);
        assert!(dev.settings.spdif_professional);
    }

    #[test]
    fn uc_scene_apply_keeps_the_device_termination() {
        let (mut dev, writes) = open_uc_with_settings(0x4a21);
        let mut scene = dev.capture_scene();
        scene.settings.word_clock_termination = false;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings.word_clock_termination);
        assert!(!writes
            .lock()
            .unwrap()
            .iter()
            .any(|x| matches!(x, Write::Vendor(protocol::req::SETTINGS, _, 1487))));
    }

    #[test]
    fn uc_word_clock_termination_capability_follows_the_revision() {
        // The earlier UC (Hw Rev 3, firmware 127) sets termination with a
        // rear mechanical switch; bit 0 is inert, so no software control is
        // reported. The later UC (Hw Rev 6, firmware 138, UCX board) and the
        // UCX report software termination. Firmware 128-137 is unmeasured
        // and treated as the earlier revision.
        let (mut dev, _) = open(Model::Uc);
        dev.info.firmware = 127;
        assert!(!dev.capabilities().word_clock_termination);
        assert!(dev.set_word_clock_termination(true).is_err());
        assert!(!dev.settings.word_clock_termination);
        dev.info.firmware = 137;
        assert!(!dev.capabilities().word_clock_termination);
        dev.info.firmware = 138;
        assert!(dev.capabilities().word_clock_termination);
        let (ucx, _) = open(Model::Ucx);
        assert!(ucx.capabilities().word_clock_termination);
    }

    #[test]
    fn uc_scene_apply_writes_only_the_mixer_group() {
        let (mut dev, writes) = open(Model::Uc);
        let mut scene = dev.capture_scene();
        scene.settings.clock_source = "SPDIF Coaxial".into();
        scene.settings.optical_out_spdif = true;
        scene.inputs[0].gain = Some(20);
        scene.inputs[0].phantom = true;
        scene.inputs[2].pad = true;
        scene.inputs[2].instrument = true;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();

        let w = writes.lock().unwrap();
        // Device-owned writes must not be part of a scene apply.
        assert!(!w
            .iter()
            .any(|x| matches!(x, Write::Vendor(protocol::req::LEVELS, ..))));
        assert!(!w
            .iter()
            .any(|x| matches!(x, Write::Vendor(protocol::req::SETTINGS, _, 1487))));
        assert!(!w
            .iter()
            .any(|x| matches!(x, Write::Vendor(protocol::req::PGA, _, 0..=3))));
        // The mixer still goes through.
        assert!(w
            .iter()
            .any(|x| matches!(x, Write::Vendor(protocol::req::MIXER, ..))));
        // Switches/clock are device-known, so the scene's values were not
        // displayed.  Input gain has no readback; the last known value is
        // left for display and still not written.
        assert_eq!(dev.inputs()[0].gain, Some(20));
        assert!(!dev.inputs()[0].phantom);
        assert_eq!(dev.settings().clock_source, "Internal");
    }

    #[test]
    fn ucx_input_ms_proc_writes_nn05_and_the_ms_matrix() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.settings.input_pair_link = vec![true, true];
        dev.inputs[0].volumes[0] = 0.5;
        dev.inputs[1].volumes[0] = 0.5;
        dev.inputs[0].width = 1.0;
        writes.lock().unwrap().clear();
        dev.set_input_ms_proc(0, true).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x0005, 1)])));
        assert!(w.contains(&Write::Words(vec![(0x0105, 1)])));
        // Pair 0 is Phones 7/8 (DSP 6/7).  For gl = gr = 0.5 the M/S
        // encoder writes L/2, R/2, L/2, -R/2 = ±0.25.
        let ms = ucx::matrix_gain(0.25);
        let neg = ucx::matrix_gain(-0.25);
        assert!(w.contains(&Write::Words(vec![(0x4180, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x4181, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x41C0, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x41C1, neg)])));
        drop(w);

        writes.lock().unwrap().clear();
        dev.set_input_ms_proc(0, false).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x0005, 0)])));
        assert!(w.contains(&Write::Words(vec![(0x4180, ucx::matrix_gain(0.5))])));
        assert!(w.contains(&Write::Words(vec![(0x41C1, ucx::matrix_gain(0.5))])));
    }

    #[test]
    fn ucx_playback_ms_proc_rewrites_the_matrix() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.playbacks[0].volumes[0] = 0.5;
        dev.playbacks[1].volumes[0] = 0.5;
        dev.playbacks[0].width = 1.0;
        writes.lock().unwrap().clear();
        dev.set_playback_ms_proc(0, true).unwrap();
        let w = writes.lock().unwrap();
        let ms = ucx::matrix_gain(0.25);
        let neg = ucx::matrix_gain(-0.25);
        assert!(w.contains(&Write::Words(vec![(0x41A0, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x41A1, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x41E0, ms)])));
        assert!(w.contains(&Write::Words(vec![(0x41E1, neg)])));
        // No +0x180 "copy": 0x4320 is ADAT 3/4's own cell.
        assert!(!w.contains(&Write::Words(vec![(0x4320, ms)])));
    }

    #[test]
    fn ucx_playback_phase_negates_only_the_addressed_source() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.playbacks[0].volumes[0] = 0.5;
        dev.playbacks[1].volumes[0] = 0.5;
        dev.playbacks[0].width = 0.5;
        writes.lock().unwrap().clear();
        dev.set_playback_phase(0, true).unwrap();
        assert!(dev.playbacks()[0].phase);
        assert!(!dev.playbacks()[1].phase);
        let w = written_words(&writes);
        // Width 0.5 coefficients at 0.5 level: diag 0.375, cross 0.125.
        let pos_d = ucx::matrix_gain(0.375);
        let neg_d = ucx::matrix_gain(-0.375);
        let pos_c = ucx::matrix_gain(0.125);
        let neg_c = ucx::matrix_gain(-0.125);
        // Left source cells (0x41A0 L->L, 0x41E0 L->R) are negated;
        // the right source keeps its positive gains.
        assert!(w.contains(&(0x41A0, neg_d)), "left source L cell negated");
        assert!(w.contains(&(0x41E0, neg_c)), "left source R cell negated");
        assert!(w.contains(&(0x41A1, pos_c)), "right source L cell kept");
        assert!(w.contains(&(0x41E1, pos_d)), "right source R cell kept");
        // Clearing the flag restores the positive coefficients.
        writes.lock().unwrap().clear();
        dev.set_playback_phase(0, false).unwrap();
        let w = written_words(&writes);
        assert!(w.contains(&(0x41A0, pos_d)), "left source restored positive");
    }

    #[test]
    fn ucx_input_ms_proc_on_a_split_pair_stores_the_addressed_channel() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, false).unwrap();
        dev.inputs[0].volumes[0] = 0.5;
        dev.inputs[1].volumes[0] = 0.5;
        writes.lock().unwrap().clear();
        // A split member accepts its own M/S write; the partner is untouched.
        dev.set_input_ms_proc(0, true).unwrap();
        assert!(dev.inputs()[0].ms_proc);
        assert!(!dev.inputs()[1].ms_proc);
        let w = written_words(&writes);
        assert!(w.contains(&(0x0005, 1)), "addressed NN05 is written");
        assert!(!w.contains(&(0x0105, 1)), "partner NN05 is not written");
        // The odd member stores its own value too.
        dev.set_input_ms_proc(1, true).unwrap();
        assert!(dev.inputs()[1].ms_proc);
    }

    #[test]
    fn ucx_playback_ms_proc_on_a_split_pair_stores_the_addressed_channel() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_playback_linked(0, false).unwrap();
        dev.set_playback_ms_proc(0, true).unwrap();
        assert!(dev.playbacks()[0].ms_proc);
        assert!(!dev.playbacks()[1].ms_proc);
        dev.set_playback_ms_proc(1, true).unwrap();
        assert!(dev.playbacks()[1].ms_proc);
    }

    #[test]
    fn ucx_channel_width_on_a_split_pair_stores_the_addressed_channel() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_channel_width(ChannelId::Input(0), 0.5).unwrap();
        assert_eq!(dev.inputs()[0].width, 0.5);
        assert_eq!(dev.inputs()[1].width, 1.0, "partner width is untouched");
        dev.set_channel_width(ChannelId::Input(1), -0.5).unwrap();
        assert_eq!(dev.inputs()[1].width, -0.5);
        assert_eq!(dev.inputs()[0].width, 0.5, "addressed width is kept");

        dev.set_playback_linked(0, false).unwrap();
        dev.set_channel_width(ChannelId::Playback(0), 0.25).unwrap();
        assert_eq!(dev.playbacks()[0].width, 0.25);
        assert_eq!(dev.playbacks()[1].width, 1.0, "partner width is untouched");
    }

    #[test]
    fn ucx_scene_apply_keeps_each_playback_send_in_its_own_output_cell() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        // Playback 1/2 sends loud into Phones (internal pair 0, DSP 6) and
        // quieter into ADAT 3/4 (internal pair 6, DSP 12).
        for ch in 0..2 {
            scene.playbacks[ch].volumes[0] = 1.0;
            scene.playbacks[ch].volumes[6] = 0.25;
        }
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        let words = written_words(&writes);
        let last = |addr: u16| {
            words
                .iter()
                .rev()
                .find(|(a, _)| *a == addr)
                .map(|(_, v)| *v)
        };
        // The last write to each cell is that output's own coefficient, not
        // a neighbouring output's "copy".
        assert_eq!(last(0x41A0), Some(ucx::matrix_gain(1.0)));
        assert_eq!(last(0x4320), Some(ucx::matrix_gain(0.25)));
    }

    #[test]
    fn ucx_talkback_writes_the_dynamic_source_and_dims() {
        let (mut dev, writes) = open(Model::Ucx);
        // Internal pair 1 is Main (DSP 0); pair 2 is the receiver (DSP 2),
        // matching the addresses in the controlled captures.
        dev.settings.main_out = Some(1);
        dev.settings.ms_proc = true;
        dev.outputs[4].talkback = true;
        dev.outputs[5].talkback = true;
        for input in &mut dev.inputs {
            input.volumes.fill(0.0);
        }
        for playback in &mut dev.playbacks {
            playback.volumes.fill(0.0);
        }
        dev.inputs[0].volumes[2] = 1.0;
        dev.inputs[0].pans[2] = 0;
        dev.playbacks[0].volumes[1] = 1.0;
        dev.playbacks[1].volumes[1] = 1.0;
        dev.playbacks[0].volumes[2] = 1.0;
        dev.playbacks[1].volumes[2] = 1.0;
        dev.outputs[2].fx_return_db = -65.0;
        dev.outputs[3].fx_return_db = -65.0;
        dev.outputs[4].fx_return_db = -65.0;
        dev.outputs[5].fx_return_db = -65.0;
        dev.settings.mono = true;
        writes.lock().unwrap().clear();

        dev.set_talkback_with(
            true,
            &TalkbackConfig {
                source: Some(0),
                dim_db: -20.0,
                listenback: None,
                listenback_dim_db: -20.0,
            },
        )
        .unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x14e0, 0xd760)));
        assert!(words.contains(&(0x14e0, 0x0008)));
        assert!(words.contains(&(0x15e0, 0xd760)));
        assert!(words.contains(&(0x4080, 0x8b33)));
        assert!(words.contains(&(0x40a0, ucx::matrix_gain(0.1))));
        assert!(words.contains(&(0x4061, ucx::matrix_gain(0.1))));
        assert!(words.contains(&(0x1403, 0xfd76)));
        assert!(words.contains(&(0x1503, 0xfd76)));
        assert!(words.contains(&(0x3f9e, 0x0003)));

        writes.lock().unwrap().clear();
        dev.set_talkback_with(false, &TalkbackConfig::default())
            .unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x4080, 0)));
        assert!(words.contains(&(0x4061, ucx::matrix_gain(1.0))));
        assert!(words.contains(&(0x3f9e, 0x0002)));
        assert!(words.contains(&(0x1403, 0xfd76)));
    }

    #[test]
    fn ucx_talkback_listenback_same_source_omits_the_second_block() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.settings.main_out = Some(1);
        dev.outputs[4].talkback = true;
        for input in &mut dev.inputs {
            input.volumes.fill(0.0);
        }
        for playback in &mut dev.playbacks {
            playback.volumes.fill(0.0);
        }
        dev.inputs[0].volumes[1] = 1.0;
        dev.inputs[0].volumes[2] = 1.0;
        writes.lock().unwrap().clear();
        dev.set_talkback_with(
            true,
            &TalkbackConfig {
                source: Some(0),
                dim_db: -20.0,
                listenback: Some(0),
                listenback_dim_db: -20.0,
            },
        )
        .unwrap();
        let words = written_words(&writes);
        assert!(!words.iter().any(|(addr, _)| *addr == 0x14e0));
        assert!(!words.iter().any(|(addr, _)| *addr == 0x12e1));
    }

    #[test]
    fn ucx_talkback_listenback_different_source_adds_the_main_block() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.settings.main_out = Some(1);
        dev.outputs[4].talkback = true;
        for input in &mut dev.inputs {
            input.volumes.fill(0.0);
        }
        for playback in &mut dev.playbacks {
            playback.volumes.fill(0.0);
        }
        dev.inputs[0].volumes[2] = 1.0;
        dev.inputs[1].volumes[1] = 1.0;
        writes.lock().unwrap().clear();
        dev.set_talkback_with(
            true,
            &TalkbackConfig {
                source: Some(0),
                dim_db: -20.0,
                listenback: Some(1),
                listenback_dim_db: -20.0,
            },
        )
        .unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x12e1, 0xd760)));
        assert!(words.contains(&(0x4001, 0x8b33)));
    }

    #[test]
    fn ucx_talkback_without_source_writes_nothing() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_talkback_with(true, &TalkbackConfig::default())
            .unwrap();
        assert!(written_words(&writes).is_empty());
        dev.set_talkback_with(false, &TalkbackConfig::default())
            .unwrap();
        assert!(written_words(&writes).is_empty());
    }

    #[test]
    fn ucx_input_gain_state_words_update_the_model() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x0007, 400);
        dev.apply_ucx_state_word(0x0207, 15);
        assert_eq!(dev.inputs()[0].gain, Some(40));
        assert_eq!(dev.inputs()[2].gain, Some(3));
        assert_eq!(dev.inputs()[2].gain_max, Some(24));
    }

    #[test]
    fn ucx_set_gain_writes_tenths_db_and_keeps_half_db_units() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_gain(0, 40).unwrap();
        dev.set_gain(2, 3).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Words(vec![(0x0007, 400)])));
        assert!(w.contains(&Write::Words(vec![(0x0207, 15)])));
        assert_eq!(dev.inputs()[2].gain, Some(3));
    }

    #[test]
    fn ucx_state_dump_keeps_every_raw_word() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x0000, 1);
        dev.apply_ucx_state_word(0x1200, 0xff86);
        assert_eq!(dev.state_words().get(&0x0000), Some(&1));
        assert_eq!(dev.state_words().get(&0x1200), Some(&0xff86));
    }

    #[test]
    fn ucx_right_gain_keeps_the_pair_alias_in_step() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.set_input_gain_right(0, 35).unwrap();
        assert_eq!(dev.inputs()[0].gain_right, Some(35));
        assert_eq!(dev.inputs()[1].gain, Some(35));
        dev.apply_ucx_state_word(0x0107, 150);
        assert_eq!(dev.inputs()[1].gain, Some(15));
        assert_eq!(dev.inputs()[0].gain_right, Some(15));
    }

    #[test]
    fn ucx_scene_gain_wins_over_a_stale_state_word() {
        // The UCX does not report gain at connect, so the scene is the
        // authoritative preamp value; the state stream only updates live
        // encoder moves after the scene has been applied.
        let (mut dev, writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x0207, 15);
        let mut scene = dev.capture_scene();
        scene.inputs[2].gain = Some(0);
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        assert_eq!(dev.inputs()[2].gain, Some(0));
        let words = written_words(&writes);
        assert!(words
            .iter()
            .any(|(addr, value)| *addr == 0x0207 && *value == 0));
    }

    #[test]
    fn ucx_old_scene_gain_max_12_is_migrated_to_half_db_units() {
        let (mut dev, _writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.inputs[2].gain = Some(6);
        scene.inputs[2].gain_max = Some(12);
        dev.apply_scene(&scene).unwrap();
        assert_eq!(dev.inputs()[2].gain, Some(12));
        assert_eq!(dev.inputs()[2].gain_max, Some(24));
    }

    #[test]
    fn ucx_scene_apply_keeps_the_live_record_dry() {
        // Record dry is device-owned: the options word read form reports it,
        // so a scene that predates a change made on the unit does not write
        // it back over the live value.
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_eq_for_record(true).unwrap();
        let mut scene = dev.capture_scene();

        scene.settings.eq_for_record = false;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        assert!(dev.settings().eq_for_record);
        assert!(!writes.lock().unwrap().iter().any(|w| matches!(
            w,
            Write::Vendor(protocol::req::SETTINGS, value, 1487) if value & 0x0100 != 0
        )));

        dev.set_eq_for_record(false).unwrap();
        scene.settings.eq_for_record = true;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();
        assert!(!dev.settings().eq_for_record);
        assert!(!writes.lock().unwrap().iter().any(|w| matches!(
            w,
            Write::Vendor(protocol::req::SETTINGS, value, 1487) if value & 0x0100 == 0
        )));
    }

    #[test]
    fn ucx_state_mirrors_update_the_audio_config_model() {
        let (mut dev, _writes) = open(Model::Ucx);
        dev.settings.clock_source = "SPDIF Coaxial".into();
        // 0x3d20 is not a reliable clock mirror; the options-word read wins.
        dev.apply_ucx_state_word(0x3d20, 3);
        dev.apply_ucx_state_word(0x3d21, 5); // 96 kHz
        dev.apply_ucx_state_word(0x3d22, 1); // single speed
        dev.apply_ucx_state_word(0x3d40, 1); // termination
        dev.apply_ucx_state_word(0x3d41, 1); // optical S/PDIF (1 = S/PDIF)
        dev.apply_ucx_state_word(0x3d42, 1); // professional

        let settings = dev.settings();
        assert_eq!(settings.clock_source, "SPDIF Coaxial");
        assert_eq!(settings.sample_rate, 96_000);
        assert!(settings.word_clock_single_speed);
        assert!(settings.word_clock_termination);
        assert!(settings.optical_out_spdif);
        assert!(settings.spdif_professional);

        // The mirror is options-word bit 10: 0 = ADAT.
        dev.apply_ucx_state_word(0x3d41, 0);
        assert!(!dev.settings().optical_out_spdif);
    }

    #[test]
    fn ucx_full_dump_supplies_preamp_and_reference_state() {
        let (mut dev, _writes) = open(Model::Ucx);
        // The full dump is ready under the one completeness criterion:
        // over 1500 words with the terminal word present.
        for addr in 0..1600u16 {
            dev.state_words.insert(addr, 0);
        }
        dev.state_words.insert(dev_profile_sentinel(&dev), 0);
        dev.state_words.insert(0x0008, 1);    // AN1 48 V
        dev.state_words.insert(0x0207, 120);  // AN3 gain, 0.1 dB
        dev.state_words.insert(0x0208, 2);    // AN3 LoGain
        dev.state_words.insert(0x0209, 1);    // AN3 Inst
        dev.state_words.insert(0x000a, 1);    // AN1 AutoSet
        dev.state_words.insert(0x020a, 1);    // AN3 AutoSet
        dev.state_words.insert(0x1208, 2);    // Line Out reference
        dev.state_words.insert(0x1808, 0);    // Phones reference
        dev.state_words.insert(0x0407, 2);    // Line In 5-8 reference

        let state = dev.readable_state().expect("UCX readable state");
        assert!(state.dump_ready);
        assert!(state.phantom[0]);
        assert_eq!(state.input_level[2], Some(InputLevel::LoGain));
        assert!(state.instrument[0]);
        assert!(state.input_autoset[0]);
        assert!(state.input_autoset[2]);
        assert!(state.input_gain.contains(&(2, 24)));
        assert!(state.output_ref.contains(&(2, 2)));
        assert_eq!(state.input_ref_58, Some(2));

        let scene = dev.capture_scene();
        let differences = state.differences(&scene);
        assert!(differences.iter().any(|item| item.contains("AN3 Level")));
        assert!(differences.iter().any(|item| item.contains("AN1 AutoSet")));
    }

    #[test]
    fn ucx_full_dump_supplied_state_restores_the_preamp_group() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut state = ReadableState {
            from_word_dump: true,
            dump_ready: true,
            input_level: [None, None, Some(InputLevel::LoGain), None],
            input_autoset: [true, false, false, false],
            input_ref_58: Some(2),
            ..ReadableState::default()
        };
        state.phantom[0] = true;
        state.instrument[0] = true;
        state.input_gain = vec![(2, 24)];
        state.output_ref = vec![(0, 0), (2, 2)];

        dev.restore_readable(&state).unwrap();
        let words = written_words(&writes);
        assert!(words.contains(&(0x0008, 1)));
        assert!(words.contains(&(0x0208, 2)));
        assert!(words.contains(&(0x0209, 1)));
        assert!(words.contains(&(0x000a, 1)));
        assert!(words.contains(&(0x0207, 120)));
        assert!(words.contains(&(0x0407, 2)));
        assert!(words.contains(&(0x1208, 2)));
    }

    #[test]
    fn ucx_readable_state_reports_gain_and_volume_only() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.apply_ucx_state_word(0x0007, 400);
        dev.apply_ucx_state_word(0x1800, 0xfdda);
        let state = dev.readable_state().expect("UCX readable state");
        assert!(state.from_word_dump);
        assert_eq!(state.input_gain, vec![(0, 40)]);
        assert_eq!(state.output_volume.len(), 1);

        let mut scene = dev.capture_scene();
        scene.inputs[0].gain = Some(0);
        scene.outputs[0].volume = 1.0;
        let differences = state.differences(&scene);
        assert!(
            !differences.iter().any(|item| item.contains("AN1 gain")),
            "UCX input gain is not trusted at connect"
        );
        assert!(differences.iter().any(|item| item.contains("volume")));
        assert!(
            !differences.iter().any(|item| item.contains("Clock")),
            "the UCX does not read back the options word"
        );

        writes.lock().unwrap().clear();
        dev.restore_readable(&state).unwrap();
        let w = writes.lock().unwrap();
        assert!(
            !w.iter().any(|write| matches!(
                write,
                Write::Words(words) if words.iter().any(|(addr, _)| *addr == 0x0007)
            )),
            "choosing the device must not restore a gain the unit did not report at connect"
        );
        assert!(w.iter().any(|write| matches!(
            write,
            Write::Words(words) if words.iter().any(|(addr, _)| *addr == 0x1800)
        )));
    }

    #[test]
    fn ucx_options_word_composes_the_measured_bits() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();
        dev.set_word_clock_termination(true).unwrap();
        dev.set_spdif_professional(true).unwrap();
        dev.set_word_clock_single_speed(true).unwrap();
        dev.set_eq_for_record(true).unwrap();
        dev.set_optical_out_format(true).unwrap();
        // EQ + D on clears bit 8; SPDIF optical sets bit 10.
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::SETTINGS,
            0x04C8,
            1487
        )));
        dev.set_eq_for_record(false).unwrap();
        dev.set_optical_out_format(false).unwrap();
        dev.set_word_clock_termination(false).unwrap();
        assert!(writes.lock().unwrap().contains(&Write::Vendor(
            protocol::req::SETTINGS,
            0x01C0,
            1487
        )));
    }

    #[test]
    fn ucx_option_writes_keep_the_clock_source() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.set_clock_source("Word Clock").unwrap();
        writes.lock().unwrap().clear();
        dev.set_optical_out_format(true).unwrap();
        dev.set_word_clock_termination(true).unwrap();
        // Word Clock = index 3 (bits 1–2), EQ + D off, SPDIF optical,
        // termination on.
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::SETTINGS, 0x0506, 1487)));
        assert!(w.contains(&Write::Vendor(protocol::req::SETTINGS, 0x050E, 1487)));
    }

    #[test]
    fn ucx_clock_sources_exclude_ltc() {
        let (dev, _writes) = open(Model::Ucx);
        assert_eq!(
            dev.settings().clock_sources,
            vec!["Internal", "SPDIF Coaxial", "Optical", "Word Clock"]
        );
        let (mut dev, _writes) = open(Model::Ucx);
        assert!(dev.set_clock_source("LTC").is_err());
        assert_eq!(dev.settings().clock_source, "Internal");
    }

    #[test]
    fn every_uc_and_ucx_profile_clock_name_is_encodable() {
        // The profile owns the offered names; the setter maps above
        // only encode them. Every name a profile lists must encode.
        for model in [Model::Uc, Model::Ucx] {
            let (mut dev, _writes) = open(model);
            let sources = dev.settings().clock_sources.clone();
            assert!(!sources.is_empty(), "{model:?}");
            for source in sources {
                dev.set_clock_source(&source)
                    .unwrap_or_else(|e| panic!("{model:?} {source}: {e:?}"));
                assert_eq!(dev.settings().clock_source, source);
            }
        }
    }

    #[test]
    fn ucx_scene_keeps_its_preamp_group_at_connect() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.inputs[0].gain = Some(20);
        scene.inputs[0].phantom = true;
        scene.inputs[0].autoset = true;
        scene.inputs[2].level = Some(InputLevel::LoGain);
        scene.inputs[2].ref_level = 2;
        scene.inputs[2].instrument = true;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();

        let inputs = dev.inputs();
        assert_eq!(inputs[0].gain, Some(20));
        assert!(inputs[0].phantom);
        assert!(inputs[0].autoset);
        assert_eq!(inputs[2].level, Some(InputLevel::LoGain));
        assert_eq!(inputs[2].ref_level, 2);
        assert!(inputs[2].instrument);

        // The UCX stores these but does not report them at connect, so the
        // scene must be written to make the GUI and hardware agree.
        let words = written_words(&writes);
        let last = |addr: u16| {
            words
                .iter()
                .rev()
                .find(|(a, _)| *a == addr)
                .map(|(_, v)| *v)
        };
        assert_eq!(last(0x0007), Some(200), "input 1 gain 20.0 dB");
        assert_eq!(last(0x0008), Some(1), "input 1 48 V");
        assert_eq!(last(0x0209), Some(1), "input 3 instrument");
        assert_eq!(last(0x0208), Some(2), "input 3 LoGain level");
    }

    #[test]
    fn ucx_device_group_readback_uses_scene_for_record_dry() {
        // The UCX options word read form returns the live options under mask
        // 0x05cf (measured on firmware 46), so the device-owned options are
        // read at open and win over a scene that may predate a change made
        // elsewhere, as on the UC. Record dry is bit 8 of the same word.
        // Device word 0x04CE: Word Clock clock, optical SPDIF, SPDIF
        // professional, single speed, termination on, EQ + D for Record
        // enabled.
        let (mut dev, writes) = open_ucx_with_settings(0x04CE);
        let mut scene = dev.capture_scene();
        scene.settings.clock_source = "Internal".into();
        scene.settings.optical_out_spdif = false;
        scene.settings.spdif_professional = false;
        scene.settings.word_clock_single_speed = false;
        scene.settings.word_clock_termination = false;
        scene.settings.eq_for_record = false;
        scene.settings.line_out_ref = 1;
        scene.settings.phones_ref = 2;
        scene.settings.line_in_ref_58 = 3;
        writes.lock().unwrap().clear();
        dev.apply_scene(&scene).unwrap();

        let settings = dev.settings();
        assert_eq!(settings.clock_source, "Word Clock");
        assert!(settings.optical_out_spdif);
        assert!(settings.spdif_professional);
        assert!(settings.word_clock_single_speed);
        assert!(settings.word_clock_termination);
        assert!(settings.eq_for_record);
        // The reference levels are device-owned and unreadable, so the scene
        // is written at connect to keep the GUI and hardware in step.
        let words = written_words(&writes);
        let last = |addr: u16| {
            words
                .iter()
                .rev()
                .find(|(a, _)| *a == addr)
                .map(|(_, v)| *v)
        };
        assert_eq!(last(0x1208), Some(1));
        assert_eq!(last(0x1808), Some(2));
        assert_eq!(last(0x0407), Some(3));
        // The options word written at connect carries the device values,
        // including record dry, which the options read form reports.
        assert!(writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Vendor(protocol::req::SETTINGS, 0x04CE, 1487))));
    }

    #[test]
    fn ucx_reads_word_clock_termination_at_open() {
        // Bit 3 of the options word is the UCX termination. Without the read
        // a connect would write termination off over a unit that has it on.
        let (dev, _) = open_ucx_with_settings(0x0008);
        assert!(dev.settings.word_clock_termination);
        let (dev, _) = open_ucx_with_settings(0x0000);
        assert!(!dev.settings.word_clock_termination);
    }

    #[test]
    fn ucx_scene_apply_keeps_the_device_rate() {
        let (mut dev, writes) = open(Model::Ucx);
        let before = dev.settings().sample_rate;
        let mut scene = dev.capture_scene();
        scene.settings.sample_rate = 44_100;
        writes.lock().unwrap().clear();

        dev.apply_scene(&scene).unwrap();

        // The rate is device-owned: a scene apply does not move the model or
        // write the family word. The host moves the clock through the rate
        // path.
        assert_eq!(dev.settings().sample_rate, before);
        assert!(!writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Vendor(protocol::req::SETTINGS, 0x0010, 48))));
    }

    #[test]
    fn ucx_scene_applies_fx_sends_solo_and_phase() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.inputs[0].fx_send_db = -24.0;
        scene.playbacks[0].fx_send_db = -18.0;
        scene.inputs[0].phase = true;
        scene.inputs[0].phase_r = true;
        scene.outputs[0].phase_l = true;
        scene.outputs[1].phase_r = true;
        scene.inputs[0].solo = true;

        dev.apply_scene(&scene).unwrap();

        assert_eq!(dev.inputs()[0].fx_send_db, -24.0);
        assert_eq!(dev.playbacks()[0].fx_send_db, -18.0);
        assert!(dev.inputs()[0].phase);
        assert!(dev.inputs()[0].phase_r);
        assert!(dev.outputs()[0].phase_l);
        assert!(dev.outputs()[1].phase_r);
        assert!(dev.solo(ChannelId::Input(0)).unwrap());
        assert!(dev.inputs()[0].solo);

        let mut cleared = dev.capture_scene();
        cleared.inputs[0].fx_send_db = -65.0;
        cleared.playbacks[0].fx_send_db = -65.0;
        cleared.inputs[0].phase = false;
        cleared.inputs[0].phase_r = false;
        cleared.outputs[0].phase_l = false;
        cleared.outputs[1].phase_r = false;
        cleared.inputs[0].solo = false;

        writes.lock().unwrap().clear();
        dev.apply_scene(&cleared).unwrap();

        let words = written_words(&writes);
        assert!(
            words.contains(&(0x47a0, 0)),
            "a -65 dB playback FX send must write zero"
        );
        assert!(
            words.contains(&(0x47e0, 0)),
            "the mirrored playback FX send must use +0x40, not +0x41"
        );
        assert!(
            !words
                .iter()
                .any(|(a, _)| (0x47b2..=0x47df).contains(a) || (0x47f2..=0x4803).contains(a)),
            "playback FX sends must not spill into the next register family"
        );
        assert_eq!(dev.inputs()[0].fx_send_db, -65.0);
        assert_eq!(dev.playbacks()[0].fx_send_db, -65.0);
        assert!(!dev.inputs()[0].phase);
        assert!(!dev.inputs()[0].phase_r);
        assert!(!dev.outputs()[0].phase_l);
        assert!(!dev.outputs()[1].phase_r);
        assert!(!dev.solo(ChannelId::Input(0)).unwrap());
        assert!(!dev.inputs()[0].solo);
    }

    #[test]
    fn a_mono_playback_fx_send_scales_both_destinations_by_0_71() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.playbacks[0].split = true;
        dev.playbacks[1].split = true;
        writes.lock().unwrap().clear();

        dev.set_channel_fx_send(ChannelId::Playback(0), 0.0)
            .unwrap();

        // The desktop flush expands a mono playback send by the literal
        // 0.71 factor to both FX destinations (0x47a0 and its +0x40 twin).
        let words = written_words(&writes);
        let expected = ucx::matrix_gain(0.71);
        assert!(words.contains(&(0x47a0, expected)), "words {words:?}");
        assert!(words.contains(&(0x47e0, expected)), "words {words:?}");
    }

    #[test]
    fn a_linked_odd_playback_fx_send_writes_zero_left_and_full_right() {
        let (mut dev, writes) = open(Model::Ucx);
        writes.lock().unwrap().clear();

        dev.set_channel_fx_send(ChannelId::Playback(1), 0.0)
            .unwrap();

        let words = written_words(&writes);
        assert!(words.contains(&(0x47a1, 0)), "words {words:?}");
        assert!(
            words.contains(&(0x47e1, ucx::matrix_gain(1.0))),
            "words {words:?}"
        );
    }

    #[test]
    fn a_linked_ms_playback_fx_send_halves_and_negates_the_odd_right() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.playbacks[0].ms_proc = true;
        dev.playbacks[1].ms_proc = true;
        writes.lock().unwrap().clear();

        dev.set_channel_fx_send(ChannelId::Playback(1), 0.0)
            .unwrap();

        let words = written_words(&writes);
        assert!(
            words.contains(&(0x47a1, ucx::matrix_gain(0.5))),
            "words {words:?}"
        );
        assert!(
            words.contains(&(0x47e1, ucx::matrix_gain(-0.5))),
            "words {words:?}"
        );
    }

    #[test]
    fn a_mono_playback_fx_send_applies_the_phase_negate() {
        let (mut dev, writes) = open(Model::Ucx);
        dev.playbacks[0].split = true;
        dev.playbacks[1].split = true;
        dev.playbacks[0].phase = true;
        writes.lock().unwrap().clear();

        dev.set_channel_fx_send(ChannelId::Playback(0), 0.0)
            .unwrap();

        let words = written_words(&writes);
        let expected = ucx::matrix_gain(-0.71);
        assert!(words.contains(&(0x47a0, expected)), "words {words:?}");
        assert!(words.contains(&(0x47e0, expected)), "words {words:?}");
    }

    #[test]
    fn ucx_scene_writes_input_record_enable() {
        let (mut dev, writes) = open(Model::Ucx);
        let mut scene = dev.capture_scene();
        scene.inputs[0].record = true;
        scene.inputs[1].record = true;

        dev.apply_scene(&scene).unwrap();

        let words = written_words(&writes);
        assert!(words.contains(&(0x0003, 1)), "input 1 record register");
        assert!(words.contains(&(0x0103, 1)), "input 2 record register");
    }

    #[test]
    fn ucx_scene_without_eq_keeps_input_eq_topology() {
        // Old scene files predate input EQ and deserialize `eq` as None.
        // Applying one must not wipe the UCX profile's EQ (and with it the
        // phase control, which is gated on `eq.is_some()`).
        let (mut dev, _writes) = open(Model::Ucx);
        assert!(dev.inputs()[0].eq.is_some());
        let mut scene = dev.capture_scene();
        for input in &mut scene.inputs {
            input.eq = None;
        }
        dev.apply_scene(&scene).unwrap();
        assert!(dev.inputs()[0].eq.is_some());
        assert!(dev.inputs().iter().all(|i| i.eq.is_some()));
    }

    #[test]
    fn uc_switch_write_is_a_full_register_read_modify_write() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_pad(2, true).unwrap();
        let w = writes.lock().unwrap();
        // 0x3480 is the initial register; PAD on AN3 is bit 3.
        assert!(w.contains(&Write::Vendor(protocol::req::LEVELS, 0x3488, 0xf03f)));
        assert!(dev.inputs()[2].pad);
    }

    #[test]
    fn uc_right_gain_writes_the_odd_preamp() {
        let (mut dev, writes) = open(Model::Uc);
        writes.lock().unwrap().clear();

        dev.set_input_gain_right(0, 20).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Vendor(protocol::req::PGA, 20, 1)));
        assert_eq!(dev.inputs()[1].gain, Some(20));

        dev.set_input_gain_right(2, 12).unwrap();
        assert!(writes
            .lock()
            .unwrap()
            .contains(&Write::Vendor(protocol::req::PGA, 12, 3)));
        assert_eq!(dev.inputs()[3].gain, Some(12));
        assert!(dev.set_input_gain_right(1, 10).is_err());
    }

    #[test]
    fn uc_inputs_three_and_four_use_half_db_codes() {
        let (mut dev, writes) = open(Model::Uc);
        dev.set_gain(2, 36).unwrap();
        dev.set_gain(3, 1).unwrap();
        let w = writes.lock().unwrap();
        assert!(w.contains(&Write::Vendor(protocol::req::PGA, 36, 2)));
        assert!(w.contains(&Write::Vendor(protocol::req::PGA, 1, 3)));
        assert_eq!(dev.inputs()[2].gain_max, Some(36));
    }

    #[test]
    fn ucx_scene_apply_is_sent_in_paced_bursts() {
        let (mut dev, writes) = open(Model::Ucx);
        let scene = dev.capture_scene();
        writes.lock().unwrap().clear();
        let start = Instant::now();
        dev.apply_scene(&scene).unwrap();
        let elapsed = start.elapsed();
        let w = writes.lock().unwrap();
        let bursts: Vec<&Vec<(u16, u16)>> = w
            .iter()
            .filter_map(|x| match x {
                Write::Words(v) => Some(v),
                Write::Vendor(..) => None,
            })
            .collect();
        let words: usize = bursts.iter().map(|v| v.len()).sum();
        assert!(words > 1000, "scene shrank to {words} words");
        assert!(
            bursts
                .iter()
                .all(|v| !v.is_empty() && v.len() <= HWDEP_MAX_WORDS),
            "a burst exceeded the ABI limit"
        );
        assert!(
            bursts.iter().any(|v| v.len() > 1),
            "words were still sent one at a time"
        );
        assert!(w.len() < 100, "scene still used {} USB transfers", w.len());
        // Full bursts at the 16 ms drain gap, plus the loopback vendors.
        assert!(elapsed < Duration::from_secs(2), "scene took {elapsed:?}");
    }

    #[test]
    fn ucx_eq_band_types_are_band_specific() {
        let mut eq = InputEq::default();
        eq.bands[0].band_type = EqBandType::HighShelf;
        eq.bands[1].band_type = EqBandType::Bell;
        eq.bands[2].band_type = EqBandType::LowShelf;
        let mut s = ChannelSettings::default();
        apply_eq_to_settings(&eq, &mut s, crate::device::GenerationKey { product: 6, version: 25 });
        assert_eq!(s.eq.bands[0].kind, 0, "band 1 has no high shelf");
        assert_eq!(s.eq.bands[1].kind, 0, "band 2 is fixed to Bell");
        assert_eq!(s.eq.bands[2].kind, 0, "band 3 has no low shelf");

        eq.bands[0].band_type = EqBandType::LowShelf;
        eq.bands[2].band_type = EqBandType::HighShelf;
        apply_eq_to_settings(&eq, &mut s, crate::device::GenerationKey { product: 6, version: 25 });
        assert_eq!(s.eq.bands[0].kind, 1);
        assert_eq!(s.eq.bands[1].kind, 0);
        assert_eq!(s.eq.bands[2].kind, 1);

        eq.bands[2].band_type = EqBandType::LowPass;
        apply_eq_to_settings(&eq, &mut s, crate::device::GenerationKey { product: 6, version: 25 });
        assert_eq!(s.eq.bands[2].kind, 2);
    }

    #[test]
    fn meter_bank_reads_the_latest_power() {
        let mut b = [0u8; 244];
        // Power word at -3 dBFS: inside the -65..+6 conversion range.
        b[0..8].copy_from_slice(&(1u64 << 54).to_le_bytes());
        b[240..244].copy_from_slice(&0x2222_2222u32.to_le_bytes());
        let p = MeterPacket::parse(&b).unwrap();
        let mut bank = MeterBank::default();
        bank.apply(&p);
        assert!(bank.playback(0) > 0.0);
        assert_eq!(bank.output(0, false), 0.0);
    }

    #[test]
    fn meter_bank_taps_are_the_pre_and_post_effects_pages() {
        // Distinct power per page: the standard tap reads the
        // pre-effects pages, the Post FX tap the post-effects pages.
        let packet = |tag: u32, power: u64, peak: u32| {
            let mut b = [0u8; 244];
            b[0..8].copy_from_slice(&power.to_le_bytes());
            b[160..164].copy_from_slice(&peak.to_le_bytes());
            b[240..244].copy_from_slice(&tag.to_le_bytes());
            MeterPacket::parse(&b).unwrap()
        };
        let mut bank = MeterBank::default();
        bank.apply(&packet(0x5555_5555, 512 * 10_000, 10_000)); // input pre
        bank.apply(&packet(0x1111_1111, 512 * 40_000, 40_000)); // input post
        bank.apply(&packet(0x3333_3333, 512 * 20_000, 20_000)); // output pre
        bank.apply(&packet(0x6666_6666, 512 * 80_000, 80_000)); // output post
        assert_eq!(bank.input(0), db_to_linear(protocol::power_dbfs(512 * 10_000)));
        assert_eq!(bank.input_post(0), db_to_linear(protocol::power_dbfs(512 * 40_000)));
        assert_eq!(bank.input_peak(0), db_to_linear(protocol::peak_dbfs(10_000)));
        assert_eq!(bank.input_post_peak(0), db_to_linear(protocol::peak_dbfs(40_000)));
        assert_eq!(bank.output(0, false), db_to_linear(protocol::power_dbfs(512 * 20_000)));
        assert_eq!(bank.output(0, true), db_to_linear(protocol::power_dbfs(512 * 80_000)));
        assert_eq!(bank.output_peak(0, false), db_to_linear(protocol::peak_dbfs(20_000)));
        assert_eq!(bank.output_peak(0, true), db_to_linear(protocol::peak_dbfs(80_000)));
    }

    // State-word rate decode (UC spec §9.1 / UCX spec §11.7). The bytes are
    // the little-endian `0x11` state word; clock source is bits 9–11 and each
    // source has its own rate-index field into the shared nine-rate table.
    fn state_word(word: u32) -> [u8; 4] {
        word.to_le_bytes()
    }

    #[test]
    fn state_word_internal_clock_decodes_the_top_byte() {
        // clock source 7 (internal); top byte is the rate index.
        for (index, rate) in [(1u32, 44_100u32), (2, 48_000), (6, 96_000), (10, 192_000)] {
            let w = (7 << 9) | (index << 24);
            assert_eq!(Fireface::decode_state_word_rate(&state_word(w)), Some(rate));
        }
    }

    #[test]
    fn state_word_internal_ignores_the_external_fields() {
        // Internal top byte 2 (48 kHz) with arbitrary external-source fields.
        let w = (7 << 9) | (2 << 24) | (5 << 12) | (6 << 16) | (1 << 20);
        assert_eq!(
            Fireface::decode_state_word_rate(&state_word(w)),
            Some(48_000)
        );
    }

    #[test]
    fn state_word_external_sources_decode_their_own_field() {
        // SPDIF coax (source 1), index 5 -> 88.2 kHz in bits 12–15.
        let w = (1 << 9) | (5 << 12);
        assert_eq!(
            Fireface::decode_state_word_rate(&state_word(w)),
            Some(88_200)
        );
        // Optical (source 2), index 6 -> 96 kHz in bits 16–19.
        let w = (2 << 9) | (6 << 16);
        assert_eq!(
            Fireface::decode_state_word_rate(&state_word(w)),
            Some(96_000)
        );
        // Word clock (source 3), index 1 -> 44.1 kHz in bits 20–23.
        let w = (3 << 9) | (1 << 20);
        assert_eq!(
            Fireface::decode_state_word_rate(&state_word(w)),
            Some(44_100)
        );
    }

    #[test]
    fn state_word_short_read_is_none() {
        assert_eq!(Fireface::decode_state_word_rate(&[0, 0, 0]), None);
        assert_eq!(Fireface::decode_state_word_rate(&[]), None);
    }

    #[test]
    fn state_word_out_of_range_external_index_falls_back_to_internal() {
        // SPDIF coax source with an out-of-table index (15); the internal top
        // byte (1 -> 44.1 kHz) is the defensive fallback.
        let w = (1 << 9) | (15 << 12) | (1 << 24);
        assert_eq!(
            Fireface::decode_state_word_rate(&state_word(w)),
            Some(44_100)
        );
    }

    #[test]
    fn ucx_input_sync_reports_locked_coax_only() {
        // Internal 48 kHz, coax locked and in sync, coax rate 48 kHz.  This
        // is the desk word measured with the UC feeding the UCX.
        let w = 0x02f0_2f11;
        let sync = Fireface::decode_ucx_input_sync(w);
        assert_eq!(sync.len(), 1);
        let coax = sync[0];
        assert_eq!(coax.input, SyncInput::SpdifCoax);
        assert!(coax.lock);
        assert!(coax.sync);
        assert_eq!(coax.rate, Some(48_000));
    }

    #[test]
    fn ucx_input_sync_keeps_a_signal_that_is_not_locked() {
        // Coax has a rate but no lock: the row stays, with no rate shown.
        let w = (7 << 9) | (1 << 12) | (2 << 24);
        let sync = Fireface::decode_ucx_input_sync(w);
        assert_eq!(sync.len(), 1);
        let coax = sync[0];
        assert!(!coax.lock);
        assert_eq!(coax.rate, Some(44_100));
    }

    #[test]
    fn ucx_input_sync_omits_inputs_without_a_signal() {
        // All three rate fields are the no-signal sentinel 15.
        let w = (7 << 9) | (15 << 12) | (15 << 16) | (15 << 20) | (2 << 24);
        assert!(Fireface::decode_ucx_input_sync(w).is_empty());
    }

    #[test]
    fn ucx_input_sync_reports_optical_and_word_clock() {
        let w = (7 << 9) | (6 << 16) | (1 << 20) | 0x66;
        let sync = Fireface::decode_ucx_input_sync(w);
        assert_eq!(sync.len(), 2);
        let optical = sync[0];
        assert_eq!(optical.input, SyncInput::Optical);
        assert!(optical.lock && optical.sync);
        assert_eq!(optical.rate, Some(96_000));
        let word = sync[1];
        assert_eq!(word.input, SyncInput::WordClock);
        assert!(word.lock && word.sync);
        assert_eq!(word.rate, Some(44_100));
    }
}
