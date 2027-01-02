use crate::capabilities::DeviceCapabilities;
use crate::channel::{
    ChannelId, Dynamics, Echo, EqBandType, InputChannel, InputEq, InputLevel, OutputChannel,
    PlaybackChannel, Reverb, RoomEq, Sensitivity,
};
use crate::error::Error;
use crate::scene::Scene;
use totalcontrol_protocol::{FieldBinding, Scalar};

/// Copy the even channel's pair-shared strip into the odd channel.
///
/// A re-link folds the split pair back into one strip and the host keeps the
/// even channel's value, so the odd channel's edits are discarded.  Gain and
/// phase are per channel and stay as each channel stores them; a split
/// reveals the odd channel's own strip unchanged.
pub(crate) fn mirror_input_strip(inputs: &mut [InputChannel], pair: usize) {
    let left = pair * 2;
    let right = left + 1;
    if right >= inputs.len() {
        return;
    }
    let source = inputs[left].clone();
    let target = &mut inputs[right];
    target.mute = source.mute;
    target.solo = source.solo;
    target.phantom = source.phantom;
    target.pad = source.pad;
    target.instrument = source.instrument;
    target.sensitivity = source.sensitivity;
    target.level = source.level;
    target.autoset = source.autoset;
    target.dynamics = source.dynamics.clone();
    target.ref_level = source.ref_level;
    target.eq = source.eq.clone();
    target.pfl = source.pfl;
    target.record = source.record;
    target.trim = source.trim;
    target.width = source.width;
    target.ms_proc = source.ms_proc;
    target.fx_send_db = source.fx_send_db;
}

/// Host-side Talkback configuration.  These values are deliberately not part
/// of [`DeviceSettings`] or a scene: they configure how the momentary
/// Talkback switch rewrites the monitor mix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TalkbackConfig {
    /// Hardware input used as the talkback microphone.  The index is the
    /// device input index, not the display position.
    pub source: Option<usize>,
    pub dim_db: f32,
    /// Hardware input sent back to Main while Talkback is active.
    pub listenback: Option<usize>,
    pub listenback_dim_db: f32,
}

impl Default for TalkbackConfig {
    fn default() -> Self {
        Self {
            source: None,
            dim_db: -20.0,
            listenback: None,
            listenback_dim_db: -20.0,
        }
    }
}

/// Balance of a linked pair, from its two channel volumes. The louder
/// side is the pair level, so this matches the linked fader. The same
/// formula applies to input, playback and output pairs.
pub fn output_balance_from_volumes(left: f32, right: f32) -> i8 {
    let peak = left.max(right);
    if peak <= 0.0 {
        0
    } else {
        (((right - left) / peak) * 100.0)
            .round()
            .clamp(-100.0, 100.0) as i8
    }
}

/// Split a linked pair level into its two channel volumes. This is the
/// inverse of [`output_balance_from_volumes`] and keeps a split/re-link
/// round trip stable.
pub fn output_balance_to_volumes(volume: f32, balance: i8) -> (f32, f32) {
    let volume = volume.clamp(0.0, 2.0);
    let balance = balance.clamp(-100, 100) as f32 / 100.0;
    let left = volume * if balance > 0.0 { 1.0 - balance } else { 1.0 };
    let right = volume * if balance < 0.0 { 1.0 + balance } else { 1.0 };
    (left, right)
}

/// The two channel ids of the pair containing `channel`.
pub(crate) fn pair_channels(channel: ChannelId) -> (ChannelId, ChannelId) {
    match channel {
        ChannelId::Input(i) => (ChannelId::Input(i & !1), ChannelId::Input(i | 1)),
        ChannelId::Playback(i) => (ChannelId::Playback(i & !1), ChannelId::Playback(i | 1)),
        ChannelId::Output(i) => (ChannelId::Output(i & !1), ChannelId::Output(i | 1)),
    }
}

/// Combine the two mono block gains of an unlinked source into the stereo
/// pair on re-link.  TotalMix sums the energy and derives the equal-power
/// pan from the two gains.
pub(crate) fn fold_split_mono(left: f32, right: f32) -> (f32, i8) {
    let left = left.max(0.0);
    let right = right.max(0.0);
    let level = (left * left + right * right).sqrt().clamp(0.0, 2.0);
    let pan = if level <= 0.0 {
        0
    } else {
        let theta = right.atan2(left);
        ((theta * 4.0 / std::f32::consts::PI - 1.0) * 100.0)
            .round()
            .clamp(-100.0, 100.0) as i8
    };
    (level, pan)
}

fn linear_to_db(v: f32) -> f32 {
    if v <= 0.0 {
        -200.0
    } else {
        20.0 * v.log10()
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

/// The two channel volumes for a linked pair fader move.
///
/// Both sides receive the same dB offset, which preserves the balance. A
/// silent pair carries no ratio, so the stored balance rebuilds both sides
/// on the way up instead of leaving the second channel at zero.
pub(crate) fn linked_output_volumes(
    target: f32,
    left: f32,
    right: f32,
    balance: i8,
) -> (f32, f32) {
    let target = target.clamp(0.0, 2.0);
    let current = left.max(right);
    if target <= 0.0 {
        (0.0, 0.0)
    } else if current <= 0.0 {
        output_balance_to_volumes(target, balance)
    } else {
        let delta = linear_to_db(target) - linear_to_db(current);
        (
            db_to_linear(linear_to_db(left) + delta).clamp(0.0, 2.0),
            db_to_linear(linear_to_db(right) + delta).clamp(0.0, 2.0),
        )
    }
}

/// Global device-level settings.
///
/// On the UCX the options word maps these fields to bits 0–3, 6, 7, 8 and 10.
/// Bits 9, 11, 12–13, 14 and 15 are transport or fixed device state (MIDI,
/// stream/interface mode, large buffer) and are not represented here.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeviceSettings {
    /// Current clock source (e.g. "Internal", "AutoSync").
    /// Device-owned: read from the unit's state mirrors and not serialized in
    /// a workspace or scene.
    #[serde(default, skip_serializing)]
    pub clock_source: String,
    /// Every valid value for `clock_source`, as reported by the
    /// hardware's own enum control (not hardcoded — a different model
    /// could expose a different set). Empty until a real device has
    /// been attached; `#[serde(default)]` for old Scene JSON.
    #[serde(default, skip_serializing)]
    pub clock_sources: Vec<String>,
    /// The unit's DSP-software version word (UCX dump word `0x3f00`
    /// high byte), stamped from served records or the device by the
    /// GUI mirror paths. Zero means not yet observed; consumers map
    /// it to the host constructor default (1000) before applying
    /// the reverb generation law. Device-owned, never serialized.
    #[serde(default, skip_serializing)]
    pub dsp_software_version: u16,
    /// SPDIF optical mode (true = optical, false = coaxial). No
    /// matching ALSA control was found on the Babyface Pro FS (its
    /// SPDIF I/O appears to be optical-only, with no toggle) — this
    /// field is currently unmapped and always `false`.
    #[serde(default, skip_serializing)]
    pub spdif_optical: bool,
    /// SPDIF emphasis (`IEC958 Emphasis`).
    ///
    /// **Vestigial since 2026-09-12 — read-only, in practice always
    /// `false`.** This and the two fields below are only ever populated
    /// by `BabyfacePro::attach_mixer_elements`, from generic IEC958
    /// controls that exist solely in Class Compliant mode, which
    /// `BabyfacePro::open` now refuses. Their setters were removed at
    /// the same time (they were never Babyface Pro features — see the
    /// note next to `set_optical_out_format`). Kept as fields so scenes
    /// written before that date keep round-tripping unchanged; the
    /// card's real optical/SPDIF state is `optical_out_spdif`.
    #[serde(default, skip_serializing)]
    pub spdif_emphasis: bool,
    /// SPDIF professional/consumer format flag (`IEC958 Pro Mask`).
    /// Vestigial — see [`DeviceSettings::spdif_emphasis`].
    #[serde(default, skip_serializing)]
    pub spdif_professional: bool,
    /// Whether the SPDIF output is actively transmitting (`IEC958
    /// Switch`, shown as `"IEC958"` in the simple-mixer view — the
    /// standard generic ALSA S/PDIF enable switch, not RME-specific).
    /// Vestigial — see [`DeviceSettings::spdif_emphasis`].
    /// `#[serde(default)]` so scenes saved before this field existed
    /// still deserialize (same pattern as `Scene::model`).
    #[serde(default, skip_serializing)]
    pub spdif_enabled: bool,
    /// Pitch/varispeed in percent (-5..+5). 0 = nominal.
    #[serde(default)]
    pub pitch_percent: f32,
    /// MS-proc engaged (the AN2 "side" crosspoints are muted).
    #[serde(default)]
    pub ms_proc: bool,
    /// AN 1>2 engaged (0x17 wIdx=0x1000 flag).
    #[serde(default)]
    pub an12: bool,
    /// EQ + D for record: whether the hardware DSP EQ is applied to the
    /// recorded signal too, not just the monitor mix. Options-word bit 8
    /// (`PROTOCOL.md`'s `cap_eqr.pcap`, hardware-verified) — an
    /// RME-specific setting, distinct from the generic `spdif_*` fields
    /// above. The UCX options word read form reports the bit, so the
    /// field is device-owned and is not serialized.
    #[serde(default, skip_serializing)]
    pub eq_for_record: bool,
    /// Optical Out format: `true` = SPDIF (2-channel), `false` = ADAT
    /// (8-channel, the device default). Settings keepalive bit 10
    /// (`PROTOCOL.md`'s `cap_opt.pcap`, hardware-verified) — an
    /// RME-specific setting for the single physical optical port,
    /// distinct from the generic `spdif_*` fields above (which target
    /// the standard ALSA S/PDIF control surface this device doesn't
    /// expose). Device-owned; read from the state mirror.
    #[serde(default, skip_serializing)]
    pub optical_out_spdif: bool,
    /// Fireface 802 FS Optical 1 output format: `true` = SPDIF,
    /// `false` = ADAT. Register `0x17` bit 0 on an FS unit.
    /// Device-owned; read from the state mirror.
    #[serde(default, skip_serializing)]
    pub optical1_spdif: bool,
    /// Fireface 802 FS Optical 2 output format field value:
    /// 0 = ADAT, 1 = AES, 2 = SPDIF. Register `0x17` bit 1 stands
    /// for a nonzero value and register `0x10` bit 10 for the AES
    /// value. Device-owned; read from the state mirror.
    #[serde(default, skip_serializing)]
    pub optical2_format: u16,
    /// Control-room Dim engaged.  The attenuation is applied to the
    /// assigned Main Out and Speaker B pairs; the Phones outputs are not
    /// dimmed by this flag.  Part of the scene and workspace.  See
    /// [`RmeDevice::set_dim_with`].
    #[serde(default)]
    pub dim: bool,
    /// Control-room Dim attenuation in dB, used when restoring an active
    /// Dim state.
    #[serde(default = "default_dim_amount_db")]
    pub dim_amount_db: f32,
    /// Speaker levels saved when Dim engaged, as `(pair, left, right)`.
    /// Applying a Dim-active scene restores these levels for the next
    /// undim without attenuating twice.
    #[serde(default)]
    pub dim_saved: Vec<(usize, f32, f32)>,
    /// Control-room Speaker B switch.
    #[serde(default)]
    pub speaker_b: bool,
    /// Control-room Assign: the Main Out pair, in internal pair order.
    /// `None` = the unit's own choice.
    #[serde(default)]
    pub main_out: Option<usize>,
    /// Control-room Assign: the Main Out B (Speaker B) pair.
    #[serde(default)]
    pub main_b_out: Option<usize>,
    /// Control-room Mono on the speaker monitor path (Main Out and Speaker
    /// B).  Device-backed through the monitor flags, and part of the mixer
    /// scene.
    #[serde(default)]
    pub mono: bool,
    /// Global output-mute enable (UCX word `0x3d01`): while off the unit
    /// ignores every output mute.  A persisted leaf seeded from the
    /// unit at connect and written back by the load; documents that
    /// predate the leaf default to on, matching the connect write.
    #[serde(default = "default_output_mute_enable")]
    pub output_mute_enable: bool,
    /// Control-room Mute FX.  Device-backed by writing the monitored
    /// outputs' FX-return levels, and part of the mixer scene.
    #[serde(default)]
    pub mute_fx: bool,
    /// Control-room External Input engaged.  Runtime monitor state; the
    /// source pair and gain come from the GUI preferences and are passed to
    /// [`RmeDevice::set_external_input`].
    #[serde(default)]
    pub external_input: bool,
    /// Control-room External Input source, as the Remote state carries it.
    #[serde(default)]
    pub external_input_channel: Option<usize>,
    /// Control-room External Input gain in dB.
    #[serde(default)]
    pub external_input_gain_db: f32,
    /// Control-room Recall listening level in dB.
    #[serde(default = "default_recall_db")]
    pub recall_db: f32,
    /// Speaker B follows Main Out level changes.
    #[serde(default)]
    pub speaker_b_linked: bool,
    /// Control-room Cue/PFL target selector: 0 = Main Out, 1..4 = Phones
    /// 1..4.  The assigned pair is resolved from `main_out` or the matching
    /// Phones assignment when the target is used.
    #[serde(default)]
    pub cue_target: Option<usize>,
    /// Control-room Cue/PFL target pair, in internal pair order.
    #[serde(default)]
    pub cue_target_pair: Option<usize>,
    /// PFL replaces Solo on input/playback strips (host presentation
    /// mode, synced from the device PFL mode state).
    #[serde(default)]
    pub pfl_mode: bool,
    /// Exclusive PFL listening (one input at a time).
    #[serde(default)]
    pub pfl_exclusive: bool,
    /// Talkback momentary engage state, synced from the device
    /// Talkback runtime so remote clients display it.
    #[serde(default)]
    pub talkback_active: bool,
    /// Control-room talk channel, as the Remote channel value.
    #[serde(default)]
    pub talk_channel: Option<usize>,
    /// Control-room listen channel, as the Remote channel value.
    #[serde(default)]
    pub listen_channel: Option<usize>,
    /// Control-room Talkback dim attenuation in dB.
    #[serde(default = "default_talkback_dim_db")]
    pub talkback_dim_db: f32,
    /// Control-room Listenback dim attenuation in dB.
    #[serde(default = "default_listenback_dim_db")]
    pub listenback_dim_db: f32,
    /// TotalMix preference `ResetBalPan`: a link reset centres the pans
    /// instead of writing hard left/right.  Host-side; no Remote record.
    #[serde(default)]
    pub reset_balance_pan: bool,
    /// TotalMix preference `LinkRev`: a Main-display recompute shifts the
    /// source's FX send by the display change.  Defaults on, as in the
    /// reference preference load.  Host-side; no Remote record.
    #[serde(default = "default_link_rev")]
    pub link_rev: bool,
    /// TotalMix preference `LinkRevMain`: a level or pan write at a Main
    /// row shifts the source's FX send by the clamped delta.  Defaults
    /// off.  Host-side; no Remote record.
    #[serde(default)]
    pub link_rev_main: bool,
    /// Control-room Phones 1 assignment, as the Remote channel value.
    #[serde(default)]
    pub phones_out: Option<usize>,
    /// Control-room Phones 2 assignment, as the Remote channel value.
    #[serde(default)]
    pub phones_2_out: Option<usize>,
    /// Control-room Phones 3 assignment, as the Remote channel value.
    #[serde(default)]
    pub phones_3_out: Option<usize>,
    /// Control-room Phones 4 assignment, as the Remote channel value.
    #[serde(default)]
    pub phones_4_out: Option<usize>,
    /// FX send level in dB (-65..0, None = unset). 0 dB = max send.
    /// `Option` so old scenes (no send) stay untouched on apply.
    #[serde(default)]
    pub fx_send_db: Option<f32>,
    /// UCX global Reverb block.  `None` on backends without FX.
    #[serde(default)]
    pub reverb: Option<Reverb>,
    /// UCX global Echo block.  `None` on backends without FX.
    #[serde(default)]
    pub echo: Option<Echo>,
    /// Stereo width (-1..+1, 0 = normal). Which strip it affects is TBD.
    #[serde(default)]
    pub width: f32,
    /// Active sample rate in Hz (proprietary USB mode; the ALSA backend
    /// leaves it to the kernel driver). Device-owned: read from the unit and
    /// never serialized in a workspace. `#[serde(default)]` keeps old Scene
    /// JSON loadable.
    #[serde(default = "default_sample_rate", skip_serializing)]
    pub sample_rate: u32,
    /// UC Gain-tab reference codes.  These are device-owned: read from
    /// `0x17` and written only when the user changes them.
    #[serde(default, skip_serializing)]
    pub line_in_ref: u16,
    /// UCX Line In reference for inputs 5-8 (one shared group).
    #[serde(default, skip_serializing)]
    pub line_in_ref_58: u16,
    #[serde(default, skip_serializing)]
    pub line_out_ref: u16,
    #[serde(default, skip_serializing)]
    pub phones_ref: u16,
    /// Word-clock output single-speed option (UCX options bit 6).
    #[serde(default, skip_serializing)]
    pub word_clock_single_speed: bool,
    /// Word-clock input termination (UCX options bit 3).
    #[serde(default, skip_serializing)]
    pub word_clock_termination: bool,
    /// Standalone-MIDI gate (UCX word `0x3d43`): the unit firmware
    /// executes a Mackie surface on DIN itself. Device-owned; read
    /// back from the unit at open.
    #[serde(default, skip_serializing)]
    pub standalone_midi: bool,
    /// Digital input-source selector value: `false` = the first
    /// option (UFX: AES input; Fireface 802: XLR input), `true` =
    /// the second (UFX: ADAT2; Fireface 802: Optical 2). Register
    /// `0x10` bit 9. Device-owned; read from the state mirror.
    #[serde(default, skip_serializing)]
    pub input_source_adat2: bool,
    /// Word-clock output switch (register `0x17` bit 1 on the UCX II
    /// and UC II). Device-owned; read from the state mirror.
    #[serde(default, skip_serializing)]
    pub word_clock_output: bool,
    /// Input-strip stereo link mirror, kept in sync by
    /// [`RmeDevice::set_input_link`] so it's readable (the trait itself
    /// only has a setter — this is where the UI reads the current state
    /// from). `true` = linked, TotalMix's default.
    #[serde(default = "default_input_link")]
    pub input_link: bool,
    /// Per-output-pair stereo link state — index = submix pair (same
    /// indexing as [`RmeDevice::output_pair_count`]/`OUT_LABELS`).
    /// Missing/short index = linked (TotalMix's default for every pair),
    /// not a plain `#[serde(default)]` empty-vec special case — see
    /// [`RmeDevice::output_linked`]. Mirrors a real TotalMix behavior
    /// confirmed against hardware captures: the stereo-link toggle itself
    /// writes nothing to the device (it's a pure UI/model state); only
    /// the *next* volume/mute/solo write on either channel of the pair is
    /// affected by whether it's linked.
    #[serde(default)]
    pub output_link: Vec<bool>,
    /// Per-input-pair stereo link state — generic display/control
    /// grouping (one fader/mute/solo for the pair vs two independent
    /// channels), same shape and default as [`Self::output_link`] — see
    /// [`RmeDevice::input_pair_linked`]. Deliberately separate from
    /// [`Self::input_link`]: that field mirrors the AN1/2-specific
    /// hardware preamp-link flag (48V/gain bits physically written
    /// together for that one pair); this one is the same pure-UI
    /// grouping concept `output_link` uses, and applies to every input
    /// pair, not just AN1/2 — TotalMix shows a stereo button on every
    /// strip, not only the mic pair.
    #[serde(default)]
    pub input_pair_link: Vec<bool>,
}

/// Serde default for [`DeviceSettings::sample_rate`].
fn default_sample_rate() -> u32 {
    48_000
}

/// Serde default for [`DeviceSettings::dim_amount_db`].
fn default_dim_amount_db() -> f32 {
    -20.0
}

fn default_output_mute_enable() -> bool {
    true
}

fn default_link_rev() -> bool {
    true
}

/// Serde default for [`DeviceSettings::talkback_dim_db`].
fn default_talkback_dim_db() -> f32 {
    -20.0
}

/// Serde default for [`DeviceSettings::listenback_dim_db`].
fn default_listenback_dim_db() -> f32 {
    -20.0
}

/// Serde default for [`DeviceSettings::recall_db`].
fn default_recall_db() -> f32 {
    -10.0
}

/// Serde default for [`DeviceSettings::input_link`] (TotalMix's own
/// default is linked).
fn default_input_link() -> bool {
    true
}

/// Grow a legacy channel's balance vector to address `block`.  Scenes saved
/// before the field existed deserialize as an empty vector.
fn ensure_balance_len(balance: &mut Vec<i8>, block: usize) {
    if balance.len() <= block {
        balance.resize(block + 1, 0);
    }
}

/// One digital input whose sync state the unit reports. Each
/// backend reports the inputs its unit carries, under the name the
/// unit's own settings dialog gives the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncInput {
    /// S/PDIF coaxial input.
    SpdifCoax,
    /// AES input (the S/PDIF-family coaxial/professional input).
    Aes,
    /// First optical ADAT input.
    Adat1,
    /// Second optical ADAT input.
    Adat2,
    /// Optical ADAT/S/PDIF input.
    Optical,
    /// Word-clock input.
    WordClock,
}

/// Lock, sync and detected rate for one digital input, from the `0x11`
/// state word.  A `None` rate means no rate is reported (the input carries
/// no signal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSyncState {
    pub input: SyncInput,
    /// The receiver has locked to the input.
    pub lock: bool,
    /// The input is in sync with the active clock.
    pub sync: bool,
    /// The rate detected at the input, when reported.
    pub rate: Option<u32>,
}

/// Detected-rate table of the register `0x11` status word: the
/// 4-bit rate index of each digital input (bits 12–15, 16–19,
/// 20–23 and 24–27) maps through this table. Indices 12–15 carry
/// no rate. Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 7.
pub const STATUS_RATE_TABLE: [u32; 12] = [
    32_000, 44_100, 48_000, 50_000, 64_000, 88_200, 96_000, 100_000, 128_000, 176_400, 192_000,
    200_000,
];

/// Decode the reported digital inputs of one register `0x11`
/// status word. `inputs` names, per lock bit, the input that bit
/// belongs to on the unit: lock bit *i* (bits 0–3) pairs with
/// sync bit *i*+4 and the rate index at bits 12+4*i. An input is
/// reported when it carries a signal: its lock bit is set, or its
/// rate index is neither 0 nor 15. The rate is `None` for an
/// out-of-table index.
pub fn decode_status_inputs(word: u32, inputs: &[(SyncInput, u32)]) -> Vec<InputSyncState> {
    let mut out = Vec::new();
    for &(input, bit) in inputs {
        let lock = word & (1 << bit) != 0;
        let sync = word & (1 << (bit + 4)) != 0;
        let index = (word >> (12 + 4 * bit)) & 0x0f;
        let rate = if index == 15 {
            None
        } else {
            STATUS_RATE_TABLE.get(index as usize).copied()
        };
        let signal = lock || (index != 0 && index != 15);
        if signal {
            out.push(InputSyncState {
                input,
                lock,
                sync,
                rate,
            });
        }
    }
    out
}

/// Decode a register `0x1c` hardware-revision reply: at least
/// four bytes, little endian; the revision is the high 16 bits
/// of the reply word. A zero reply word means no answer.
pub fn decode_revision_word(data: &[u8]) -> Option<u32> {
    if data.len() < 4 {
        return None;
    }
    let word = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if word == 0 {
        return None;
    }
    Some(word >> 16)
}

/// One meter reading: true RMS (linear), peak (linear) and the over flag.
pub type MeterReading = (f32, f32, bool);

/// A generic RME audio interface.
///
/// Each implementation maps to a specific hardware model and knows
/// how to discover and control its ALSA mixer elements.
///
/// The device exposes a matrix (submix) mixer: each input and playback
/// channel has its own volume and pan towards every hardware output pair.
/// The generation pair generation-gated laws select on: the
/// TMFX product id and the DSP-software version word. Each
/// backend supplies its own pair; laws take the pair as values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenerationKey {
    pub product: u32,
    pub version: u16,
}

pub trait RmeDevice {
    /// Human-readable model name, decorated per backend for display in the
    /// UI (for example "Fireface UCX (mock)"). Not what scene compatibility
    /// is judged on, see [`Self::canonical_model`].
    fn model_name(&self) -> &str;

    /// The unit's serial number, when the transport reports one.
    fn serial_number(&self) -> Option<&str> {
        None
    }

    /// The unit's firmware revision, when the transport reports one.
    fn firmware_version(&self) -> Option<u32> {
        None
    }

    /// The unit's hardware revision: the high word of the register
    /// `0x1c` reply, when the transport reports one.
    fn hardware_revision(&self) -> Option<u32> {
        None
    }

    /// The (TMFX product id, DSP-software version word) pair that
    /// selects the reverb algorithm generation; see
    /// [`crate::presets::reverb_fifteen_name_generation`]. The
    /// default is the TMFX host constructor state — an
    /// unthresholded product at version 1000, i.e. the current
    /// generation — for backends with no device reverb block.
    fn reverb_generation_key(&self) -> GenerationKey {
        GenerationKey {
            product: 0,
            version: 1000,
        }
    }

    /// The device profile this handle serves, when the backend carries
    /// one. TCS derives capability-gated menu definitions from it
    /// (CLIENT-SPEC §9.1); `None` means no menu is emitted.
    fn profile_id(&self) -> Option<crate::profile::ProfileId> {
        None
    }

    /// The unit generation byte the capability mask gates on, when the
    /// backend can report one. `0xff` reads as a current unit.
    fn arc_generation(&self) -> u8 {
        0xff
    }

    /// Install the stored ARC assignment configuration into the shared
    /// ProgramKeys executor. Backends without a forwarded-remote path
    /// keep the default no-op.
    fn set_program_keys(&mut self, _config: &crate::program_keys::ProgramKeysConfig) {}

    /// Execute one host keyboard F4..F8 press (device-bank rows
    /// 7..=11) through the shared ProgramKeys executor. Backends
    /// without the executor keep the default no-op.
    fn apply_host_key(&mut self, _row: usize) {}

    /// ALSA card id of the unit, when the transport is a card.
    fn card_id(&self) -> Option<String> {
        None
    }

    /// The transport/personality short label (`IF0`, `IF5`, `PC`, `AP`),
    /// when the backend knows it. The latency tables select on this label.
    fn personality_label(&self) -> Option<&'static str> {
        None
    }

    /// The rate the unit reports it is running at, when it can be read.
    fn device_rate(&self) -> Option<u32> {
        None
    }

    /// Driver transport health counters and watermarks, when the backend
    /// exposes them.
    #[cfg(feature = "alsa")]
    fn transport_diagnostics(&self) -> Option<crate::fireface::abi::HwdepDiagnostics> {
        None
    }

    /// Set the word clock input termination.
    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "single-speed word clock is not supported on this backend".into(),
        ))
    }

    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "word clock termination is not supported on this backend".into(),
        ))
    }

    /// Set the standalone-MIDI gate: the unit firmware executes a
    /// Mackie surface on DIN itself.
    fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "standalone MIDI is not supported on this backend".into(),
        ))
    }

    /// Set the digital input-source selector (`true` = the second
    /// option: UFX ADAT2, Fireface 802 Optical 2).
    fn set_input_source(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "input source selection is not supported on this backend".into(),
        ))
    }

    /// Set the word-clock output switch.
    fn set_word_clock_output(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "word clock output is not supported on this backend".into(),
        ))
    }

    /// Set the S/PDIF output channel status format.
    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "S/PDIF format is not supported on this backend".into(),
        ))
    }

    /// Set the line-input reference level (`0` Lo Gain, `1` +4 dBu,
    /// `3` -10 dBV).
    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        let _ = code;
        Err(Error::InvalidChannel(
            "line-input reference is not supported on this backend".into(),
        ))
    }

    /// Set the shared line-input reference for inputs 5-8.
    ///
    /// The UCX stores it in one group (`0x0407`..`0x0707`).  On the UC the
    /// same group is the `0x17` Line In reference; callers use
    /// [`Self::set_line_in_ref`] there.
    fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        let _ = code;
        Err(Error::InvalidChannel(
            "line-input 5-8 reference is not supported on this backend".into(),
        ))
    }

    /// Set the line-output reference level (`2` Hi Gain, `3` +4 dBu,
    /// `1` -10 dBV).
    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        let _ = code;
        Err(Error::InvalidChannel(
            "line-output reference is not supported on this backend".into(),
        ))
    }

    /// Set the phones reference level (`1` Hi Gain, `3` +4 dBu, `2` -10 dBV).
    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        let _ = code;
        Err(Error::InvalidChannel(
            "phones reference is not supported on this backend".into(),
        ))
    }

    /// Lock, sync and detected rate of the digital inputs that
    /// carry a signal, in the order the backend reports them.
    fn input_sync_status(&self) -> Vec<InputSyncState> {
        Vec::new()
    }

    /// Model identity used for [`Scene::check_compatible`], deliberately
    /// separate from [`Self::model_name`]. Two backends that talk to the
    /// same physical device should be able to restore each other's saved
    /// scenes; only genuinely different hardware should be rejected.
    fn canonical_model(&self) -> &str {
        self.model_name()
    }

    /// The sample rates this device supports. The supported Fireface and
    /// Babyface-classic models share the nine 1x/2x/4x classes.
    fn sample_rates(&self) -> &'static [u32] {
        &crate::pw_clock::DEVICE_SAMPLE_RATES
    }

    /// Whether the DSP features that live in RME's own protocol can be
    /// driven on this connection: EQ, phase, trim, stereo split, MS
    /// processing, AN 1>2, input link, width, FX send, varispeed pitch,
    /// loopback and the front panel. Routing, preamps, gains, sample rate
    /// and clock are *not* on that list; they work on both personalities.
    ///
    /// False on the class-compliant personality, where stock
    /// `snd-usb-audio` exposes routing, preamps and clock and nothing else:
    /// the ALSA backend answers from the control grammar it detected at
    /// open, every other backend drives the full set, and the UIs use
    /// this to stop offering controls that cannot work.
    fn protocol_features(&self) -> bool {
        true
    }

    /// Whether this backend can drive output loopback (`0x15`).  Defaults
    /// to [`Self::protocol_features`]; the UC/UCX hwdep backend overrides
    /// it because loopback is a routing feature, not part of the EQ/FX set.
    fn loopback_supported(&self) -> bool {
        self.protocol_features()
    }

    /// Whether the backend can drive the low cut independently of the
    /// main EQ bypass.  The hwdep UCX path has a dedicated register.
    fn low_cut_supported(&self) -> bool {
        false
    }

    /// Whether this backend can invert a channel's phase.  Defaults to
    /// [`Self::protocol_features`]; the UC/UCX hwdep backend overrides it
    /// because the UC stores phase in the matrix sign bit even though it
    /// has no EQ/FX DSP.
    fn phase_supported(&self) -> bool {
        self.protocol_features()
    }

    /// Whether this backend can drive a hardware-output balance.  The UC
    /// implements it as unequal left/right output levels (no balance
    /// register); the UCX backend does not expose it yet.
    fn output_balance_supported(&self) -> bool {
        false
    }

    /// The complete capability set of this connection.  The defaults are
    /// derived from the individual methods below so existing backends keep
    /// answering consistently; model-specific backends override this with
    /// their static profile so the GUI has one guard to consult.
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            protocol_features: self.protocol_features(),
            eq: self.protocol_features(),
            low_cut: self.low_cut_supported(),
            loopback: self.loopback_supported(),
            no_trim: false,
            record_arm: false,
            talkback: false,
            talkback_receive: false,
            dim: false,
            speaker_b: false,
            cue: false,
            control_room: false,
            phase: self.phase_supported(),
            phase_without_eq: false,
            output_phase: false,
            output_balance: self.output_balance_supported(),
            output_balance_derived: false,
            midi_ports: self
                .profile_id()
                .map(|id| crate::profiles::profile(id).midi_ports)
                .unwrap_or(0),
            stereo_split: self.stereo_split_supported(),
            matrix_cells: self.matrix_cells_supported(),
            class_compliant: self.class_compliant(),
            input_phantom: true,
            input_pad: true,
            input_level: false,
            input_autoset: false,
            line_in_ref_group58: false,
            dynamics: false,
            fx: false,
            pitch: true,
            width: true,
            channel_width: false,
            ms_proc: true,
            an12: true,
            input_link: true,
            eq_for_record: true,
            optical_out: true,
            optical_out_fs: false,
            spdif_professional: false,
            word_clock_single_speed: false,
            global_line_refs: false,
            word_clock_termination: false,
            standalone_midi: false,
            clock_writable: self.protocol_features(),
            phones_paths: self
                .profile_id()
                .map(|id| crate::profiles::profile(id).phones_paths)
                .unwrap_or(4),
            input_source: false,
            word_clock_output: false,
        }
    }

    /// Whether this backend can toggle a playback pair's stereo split.
    /// Defaults to [`Self::protocol_features`].
    fn stereo_split_supported(&self) -> bool {
        self.protocol_features()
    }

    /// Whether this card is running the vendor's class-compliant
    /// personality.  Distinct from [`Self::protocol_features`]: a
    /// proprietary driver can expose only a v1 subset (our UCX driver:
    /// routing, gains, mutes, phantom/PAD and clock) while still speaking
    /// the vendor protocol. Defaults to `!protocol_features()` where the
    /// two coincide.
    fn class_compliant(&self) -> bool {
        !self.protocol_features()
    }

    /// Whether the device this handle was opened on is still there, and
    /// still the same one. A card that was unplugged (or re-enumerated
    /// under a new card index, e.g. by a personality switch) keeps
    /// answering a mixer or USB handle it was opened from: only a fresh
    /// lookup sees the difference, so the UI polls this instead of
    /// trusting the handle. Defaults to `true`, since a backend that
    /// cannot tell must keep assuming the best rather than flashing a
    /// false "disconnected".
    fn is_connected(&self) -> bool {
        true
    }

    /// Wait until the backend has sent every queued control write.
    ///
    /// A backend that writes asynchronously reports when the device has the
    /// state the model already holds.  A backend without a queue is ready.
    fn flush_control_writes(&self) -> Result<(), Error> {
        Ok(())
    }

    /// Number of physical stereo output pairs on this device.
    fn output_pair_count(&self) -> usize;

    /// Number of output pairs the Main display scans.  TotalMix scans only
    /// the destination pairs its class routability row declares present
    /// (`cell_helper_a`); a cell into an absent pair does not move the Main
    /// display.  Defaults to every pair.
    fn main_display_pairs(&self) -> usize {
        self.output_pair_count()
    }

    /// Hardware-output display order: each entry is the output-pair index
    /// shown at that position in the mixer's bottom row.  Defaults to the
    /// device block order; models whose TotalMix row is ordered differently
    /// override it.
    fn output_display_order(&self) -> Vec<usize> {
        (0..self.output_pair_count()).collect()
    }

    /// The factory Main Out display channel that Reset Mix restores.
    ///
    /// The value is block-3 property `0x0011` in display-channel units.  A
    /// backend that does not carry the profile value returns `0.0`.
    fn factory_main_out_channel(&self) -> f32 {
        0.0
    }

    /// Output fader levels and input gains captured by the
    /// pre-connect dump, as `(channel index, value)` pairs.  Empty
    /// when the backend has no dump readback; the dump is the
    /// ground truth for these levels at connect.
    fn dump_output_volumes(&self) -> Vec<(usize, f32)> {
        Vec::new()
    }

    fn dump_input_gains(&self) -> Vec<(usize, u32)> {
        Vec::new()
    }

    /// The block 5 preset and name tables of this model.
    fn block5_tables(&self) -> &'static [crate::presets::Block5Table] {
        crate::presets::DEFAULT_BLOCK5_TABLES
    }

    /// The UC's matrix columns are already in display order (AN1/2
    /// first, Phones last); the UCX stores them Phones-first.  Used by
    /// the GUI to keep Matrix labels and routing indices aligned.
    fn matrix_uses_display_order(&self) -> bool {
        false
    }

    /// Attempt to detect the device on the ALSA bus and open a mixer handle.
    fn open() -> Result<Self, Error>
    where
        Self: Sized;

    /// Returns a reference to all hardware input channels.
    fn inputs(&self) -> &[InputChannel];

    /// Returns a mutable reference to all hardware input channels.
    fn inputs_mut(&mut self) -> &mut [InputChannel];

    /// Returns a reference to all software playback channels.
    fn playbacks(&self) -> &[PlaybackChannel];

    /// Returns a mutable reference to all software playback channels.
    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel];

    /// Returns a reference to all physical output channels.
    fn outputs(&self) -> &[OutputChannel];

    /// Returns a mutable reference to all physical output channels.
    fn outputs_mut(&mut self) -> &mut [OutputChannel];

    /// Returns the current global device settings.
    fn settings(&self) -> &DeviceSettings;

    /// Returns a mutable reference to the global device settings.
    fn settings_mut(&mut self) -> &mut DeviceSettings;

    // ── Control operations (submix / matrix) ──────────────────────

    /// Set the volume (0.0 – 1.0) for a given channel into a specific output pair.
    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error>;

    /// Get the volume (0.0 – 1.0) for a given channel into a specific output pair.
    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error>;

    /// Record the currently selected submix destination byte (0 =
    /// Main, otherwise `2 + display channel`). Hosts serve it back
    /// as block-5 `0x0032` so a following Remote shows the same
    /// submix. Default: no-op.
    fn set_current_submix(&mut self, _dest: u8) -> Result<(), Error> {
        Ok(())
    }

    /// One source's Main-bus send (destination 0), when the backend
    /// carries a Main row. `source` is the mono index: hardware
    /// inputs 0–17, then software playbacks at 18–35. Backends
    /// without a Main row return `None` for every source.
    fn main_send(&self, _source: usize) -> Option<crate::scene::MainSend> {
        None
    }

    /// Whether the backend exposes independent mono matrix cells.  The
    /// UC/UCX hardware matrix is 36 sources × 18 output blocks; other
    /// backends only have the per-pair channel model.
    fn matrix_cells_supported(&self) -> bool {
        false
    }

    /// Start deferred metering, if the backend needs it.  Backends that
    /// receive meters from the device leave this as the default no-op.
    fn begin_metering(&mut self) {}

    /// Whether a source is routed into one output pair.  A routing exists
    /// only while its level is above -inf (GUI spec 8.1.1), so this follows
    /// the cell gain.
    fn matrix_cell_routed(&self, channel: ChannelId, pair: usize) -> bool {
        self.matrix_blocks_for_pair(pair)
            .iter()
            .any(|block| self.matrix_cell(channel, *block).is_some_and(|gain| gain > 0.0))
    }

    /// Every pair a source is routed into, in pair order.
    fn routed_pairs_for(&self, channel: ChannelId) -> Vec<usize> {
        (0..self.output_pair_count())
            .filter(|pair| self.matrix_cell_routed(channel, *pair))
            .collect()
    }

    /// Drop every routing the model holds, for Reset Mix.
    fn clear_all_routings(&mut self) {}

    /// Gain of one mono matrix cell, `block` 0–17.  `None` when the
    /// channel has no matrix row or the cell is not routed.  Default
    /// backends answer from the per-pair model.
    fn matrix_cell(&self, channel: ChannelId, block: usize) -> Option<f32> {
        if block >= self.output_pair_count() * 2 {
            return None;
        }
        self.volume(channel, block / 2).ok()
    }

    /// Write one mono matrix cell without applying the stereo-pair link.
    /// Default backends fall back to the pair write.
    fn set_matrix_cell(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        self.set_volume(channel, block / 2, gain)
    }

    /// Write the source fader record for one side of a split destination.
    /// The matrix cell carries the audio; this record carries the source
    /// fader level for the device's own fader leaf.  A backend without a
    /// separate split-fader leaf treats it as a no-op.
    fn set_split_source_fader(
        &mut self,
        _channel: ChannelId,
        _block: usize,
        _gain: f32,
    ) -> Result<(), Error> {
        Ok(())
    }

    /// Write one matrix coefficient to the device without changing the
    /// model.  The Main Out bus uses this to reach the output pair assigned
    /// as Main while that pair keeps its own stored cells.
    fn set_matrix_coefficient(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        self.set_matrix_cell(channel, block, gain)
    }

    /// The two mono matrix blocks of an output pair.  The default pair
    /// order is block 2p/2p+1; the UCX uses its display/DSP block order.
    fn matrix_blocks_for_pair(&self, pair: usize) -> [usize; 2] {
        [pair * 2, pair * 2 + 1]
    }

    /// Whether a channel has a per-block matrix override for this output
    /// pair.  Backends without a mono matrix never do.
    fn has_pair_cell_override(&self, _channel: ChannelId, _pair: usize) -> bool {
        false
    }

    /// The stored linked-pair balance for one output block.  This is a
    /// host-side value, independent of the fader, so it survives a fader
    /// at 0; the matrix cell is level × balance.
    fn pair_block_balance(&self, channel: ChannelId, block: usize) -> Option<i8> {
        match channel {
            ChannelId::Input(i) => self
                .inputs()
                .get(i)
                .and_then(|c| c.balance.get(block))
                .copied(),
            ChannelId::Playback(i) => self
                .playbacks()
                .get(i)
                .and_then(|c| c.balance.get(block))
                .copied(),
            ChannelId::Output(_) => None,
        }
    }

    /// Store a linked-pair balance for one output block without changing
    /// the fader.
    fn set_pair_block_balance(
        &mut self,
        channel: ChannelId,
        block: usize,
        balance: i8,
    ) -> Result<(), Error> {
        match channel {
            ChannelId::Input(i) => {
                if let Some(c) = self.inputs_mut().get_mut(i) {
                    ensure_balance_len(&mut c.balance, block);
                    c.balance[block] = balance;
                }
            }
            ChannelId::Playback(i) => {
                if let Some(c) = self.playbacks_mut().get_mut(i) {
                    ensure_balance_len(&mut c.balance, block);
                    c.balance[block] = balance;
                }
            }
            ChannelId::Output(_) => {}
        }
        Ok(())
    }

    /// The pair level a linked source pair shows at one mono block: the
    /// peak of its two source cells.
    fn pair_block_level(&self, channel: ChannelId, block: usize) -> f32 {
        let (left, right) = pair_channels(channel);
        self.matrix_cell(left, block)
            .unwrap_or(0.0)
            .max(self.matrix_cell(right, block).unwrap_or(0.0))
    }

    /// Move a linked pair's level at one mono block.  The stored block
    /// balance splits the level into the two source cells; it changes
    /// only on a pan gesture, never on a fader move.  With no stored
    /// balance the cells' current ratio supplies it.  Backends that
    /// serve one record per write override this to emit the single
    /// pair-level record and let the server derive the members.
    fn set_pair_block_level(
        &mut self,
        channel: ChannelId,
        block: usize,
        level: f32,
    ) -> Result<(), Error> {
        let (left, right) = pair_channels(channel);
        let balance = self.pair_block_balance(left, block).unwrap_or_else(|| {
            output_balance_from_volumes(
                self.matrix_cell(left, block).unwrap_or(0.0),
                self.matrix_cell(right, block).unwrap_or(0.0),
            )
        });
        let (left_level, right_level) = output_balance_to_volumes(level, balance);
        self.set_matrix_cell(left, block, left_level)?;
        self.set_matrix_cell(right, block, right_level)
    }

    /// Move a linked pair's balance knob at one mono block: store the
    /// block balance and re-split the current pair level into the two
    /// source cells.  At level 0 only the stored balance changes.
    fn set_pair_block_pan(
        &mut self,
        channel: ChannelId,
        block: usize,
        pan: i8,
    ) -> Result<(), Error> {
        let (left, right) = pair_channels(channel);
        let level = self.pair_block_level(left, block);
        if level > 0.0 {
            let (left_level, right_level) = output_balance_to_volumes(level, pan);
            self.set_matrix_cell(left, block, left_level)?;
            self.set_matrix_cell(right, block, right_level)?;
        }
        self.set_pair_block_balance(left, block, pan)?;
        self.set_pair_block_balance(right, block, pan)
    }

    /// One mono source's pan leaf at one destination block.  At a split
    /// destination each block carries its own pan; the stored per-block
    /// balance is that leaf.  `None` when no per-block value is stored;
    /// callers then fall back to the per-pair pan, whose pair index
    /// they supply in their own numbering.
    fn cell_pan(&self, channel: ChannelId, block: usize) -> Option<i8> {
        self.pair_block_balance(channel, block)
    }

    /// Move one mono source's pan leaf at one destination block without
    /// touching the other block.  Default backends store it as the
    /// per-block balance; recorders emit the cell pan record instead.
    fn set_cell_pan(
        &mut self,
        channel: ChannelId,
        block: usize,
        pan: i8,
    ) -> Result<(), Error> {
        self.set_pair_block_balance(channel, block, pan)
    }

    /// The balance a linked pair shows into a linked destination pair:
    /// the current channel-volume ratio while the pair level is above
    /// zero, and the stored block balance at zero, where no ratio
    /// exists.
    fn linked_pair_balance(&self, channel: ChannelId, output: usize) -> i8 {
        let (left, right) = pair_channels(channel);
        let volume = |cid: ChannelId| match cid {
            ChannelId::Input(i) => self
                .inputs()
                .get(i)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .unwrap_or(0.0),
            ChannelId::Playback(i) => self
                .playbacks()
                .get(i)
                .and_then(|c| c.volumes.get(output))
                .copied()
                .unwrap_or(0.0),
            ChannelId::Output(_) => 0.0,
        };
        let (left_volume, right_volume) = (volume(left), volume(right));
        if left_volume.max(right_volume) > 0.0 {
            return output_balance_from_volumes(left_volume, right_volume);
        }
        let block = self.matrix_blocks_for_pair(output)[0];
        self.pair_block_balance(left, block)
            .unwrap_or_else(|| output_balance_from_volumes(left_volume, right_volume))
    }

    /// Reset each source's stored balance for a freshly split output pair.
    /// A linked source pair keeps the left source in the left mono output and
    /// the right source in the right output.  A mono source has no balance:
    /// its cell pan is its own pan on both blocks.
    fn reset_pair_block_balances(&mut self, pair: usize) {
        let blocks = self.matrix_blocks_for_pair(pair);
        for i in 0..self.inputs().len() {
            let linked = self.input_pair_linked(i / 2);
            let pan = self
                .inputs()
                .get(i)
                .and_then(|c| c.pans.get(pair))
                .copied()
                .unwrap_or(0);
            if let Some(c) = self.inputs_mut().get_mut(i) {
                ensure_balance_len(&mut c.balance, blocks[1]);
                c.balance[blocks[0]] = if linked { -100 } else { pan };
                c.balance[blocks[1]] = if linked { 100 } else { 0 };
            }
        }
        for i in 0..self.playbacks().len() {
            let linked = self.playback_linked(i / 2);
            let pan = self
                .playbacks()
                .get(i)
                .and_then(|c| c.pans.get(pair))
                .copied()
                .unwrap_or(0);
            if let Some(c) = self.playbacks_mut().get_mut(i) {
                ensure_balance_len(&mut c.balance, blocks[1]);
                c.balance[blocks[0]] = if linked { -100 } else { pan };
                c.balance[blocks[1]] = if linked { 100 } else { 0 };
            }
        }
    }

    /// Fold the per-mono-block sends of the sources routed to `pair` into
    /// the stereo-pair model when the output pair is linked again.  For a
    /// linked source pair the natural cells (left source into the left
    /// output, right source into the right output) become the pair send and
    /// balance; the cross cells cannot be represented in a stereo pair and
    /// are dropped.  For a mono source the two cells become its pair level
    /// and pan.  The per-block overrides are cleared as the pair model takes
    /// over.
    fn fold_pair_sources(&mut self, pair: usize) -> Result<(), Error> {
        let blocks = self.matrix_blocks_for_pair(pair);
        for i in 0..self.inputs().len() {
            let left = ChannelId::Input(i & !1);
            let right = ChannelId::Input(i | 1);
            if self.input_pair_linked(i / 2) {
                if i % 2 != 0 {
                    continue;
                }
                // TotalMix re-centres the balance on re-link and folds the
                // level to the geometric mean of the two natural cells. The
                // split itself leaves the device send gain unchanged, so the
                // old max/ratio fold kept the split-side balance.
                let left_cell = self.matrix_cell(left, blocks[0]).unwrap_or(0.0);
                let right_cell = self.matrix_cell(right, blocks[1]).unwrap_or(0.0);
                let level = (left_cell * right_cell).sqrt();
                self.set_volume(left, pair, level)?;
                self.set_volume(right, pair, level)?;
                for block in blocks {
                    self.set_pair_block_balance(left, block, 0)?;
                    self.set_pair_block_balance(right, block, 0)?;
                }
            } else {
                let cid = ChannelId::Input(i);
                if !self.has_pair_cell_override(cid, pair) {
                    continue;
                }
                let left_cell = self.matrix_cell(cid, blocks[0]).unwrap_or(0.0);
                let right_cell = self.matrix_cell(cid, blocks[1]).unwrap_or(0.0);
                let (level, pan) = fold_split_mono(left_cell, right_cell);
                self.set_volume(cid, pair, level)?;
                self.set_pan(cid, pair, pan)?;
            }
        }
        for i in 0..self.playbacks().len() {
            let left = ChannelId::Playback(i & !1);
            let right = ChannelId::Playback(i | 1);
            if self.playback_linked(i / 2) {
                if i % 2 != 0 {
                    continue;
                }
                let left_cell = self.matrix_cell(left, blocks[0]).unwrap_or(0.0);
                let right_cell = self.matrix_cell(right, blocks[1]).unwrap_or(0.0);
                let level = (left_cell * right_cell).sqrt();
                self.set_volume(left, pair, level)?;
                self.set_volume(right, pair, level)?;
                for block in blocks {
                    self.set_pair_block_balance(left, block, 0)?;
                    self.set_pair_block_balance(right, block, 0)?;
                }
            } else {
                let cid = ChannelId::Playback(i);
                if !self.has_pair_cell_override(cid, pair) {
                    continue;
                }
                let left_cell = self.matrix_cell(cid, blocks[0]).unwrap_or(0.0);
                let right_cell = self.matrix_cell(cid, blocks[1]).unwrap_or(0.0);
                let (level, pan) = fold_split_mono(left_cell, right_cell);
                self.set_volume(cid, pair, level)?;
                self.set_pan(cid, pair, pan)?;
            }
        }
        Ok(())
    }

    /// Set the pan (-100 .. 100) for a given channel into a specific output pair.
    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error>;

    /// Get the pan (-100 .. 100) for a given channel into a specific output pair.
    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error>;

    // ── Mute / Solo ────────────────────────────────────────────────

    /// Set mute state for a channel.
    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error>;

    /// Get mute state for a channel.
    fn mute(&self, channel: ChannelId) -> Result<bool, Error>;

    /// Set solo state for a channel.
    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error>;

    /// Restore the factory channel names.
    fn reset_names(&mut self) -> Result<(), Error> {
        Ok(())
    }

    /// Set one channel's served name.  Host-model state (no register
    /// on the Fireface paths); TC-link recorders emit the name-chunk
    /// records so every client sees the same name.
    fn set_channel_name(&mut self, channel: ChannelId, name: &str) -> Result<(), Error> {
        match channel {
            ChannelId::Input(i) => {
                let c = self
                    .inputs_mut()
                    .get_mut(i)
                    .ok_or_else(|| Error::InvalidChannel(format!("input {i}")))?;
                c.name = name.to_string();
            }
            ChannelId::Playback(i) => {
                let c = self
                    .playbacks_mut()
                    .get_mut(i)
                    .ok_or_else(|| Error::InvalidChannel(format!("playback {i}")))?;
                c.name = name.to_string();
            }
            ChannelId::Output(i) => {
                let c = self
                    .outputs_mut()
                    .get_mut(i)
                    .ok_or_else(|| Error::InvalidChannel(format!("output {i}")))?;
                c.name = name.to_string();
            }
        }
        Ok(())
    }

    /// The factory name of one channel, when the backend's profile
    /// carries it.
    fn factory_channel_name(&self, _channel: ChannelId) -> Option<String> {
        None
    }

    /// Get solo state for a channel.
    fn solo(&self, channel: ChannelId) -> Result<bool, Error>;

    /// Set solo state for a channel in one output pair (submix).
    ///
    /// TotalMix solos the current submix only: every other source's send
    /// into that pair is silenced, while other pairs keep their mix.  The
    /// default keeps the whole-mixer behaviour for a backend that has no
    /// per-submix state.
    fn set_solo_at(&mut self, channel: ChannelId, pair: usize, solo: bool) -> Result<(), Error> {
        let _ = pair;
        self.set_solo(channel, solo)
    }

    /// Get the solo state of a channel in one output pair.
    fn solo_at(&self, channel: ChannelId, pair: usize) -> Result<bool, Error> {
        let _ = pair;
        self.solo(channel)
    }

    /// Silence or restore one matrix cell's effective send without changing
    /// its stored level.  Used by the per-submix mute-group override: a mute
    /// group is stored on destination cell flags, so its audible effect is a
    /// per-cell silence, never a channel-wide mute.  `block` is the physical
    /// matrix block returned by `matrix_blocks_for_pair`.
    fn set_cell_mute(
        &mut self,
        channel: ChannelId,
        block: usize,
        mute: bool,
    ) -> Result<(), Error> {
        let _ = (channel, block, mute);
        Ok(())
    }

    /// Whether one matrix cell is currently silenced by a host mute-group
    /// override.  Backends without per-cell state report false.
    fn cell_muted(&self, channel: ChannelId, block: usize) -> Result<bool, Error> {
        let _ = (channel, block);
        Ok(false)
    }

    /// Suppress the backend's own Speaker B fader coupling while the shared
    /// mixer backend owns the decoded Main/MainB cross-write law.
    fn set_output_fader_coupling_suppressed(&mut self, _suppressed: bool) {}

    // ── Preamp controls (input-only: 48V, pad, gain) ────────────────

    /// Set 48V phantom power for an input. Errors if the input isn't a
    /// Mic channel (the only type with a phantom power switch).
    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error>;

    /// Set the -20dB pad for an input. Errors if the input type has no
    /// pad switch.
    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error>;

    /// Set the Hi-Z instrument switch for an input. Backends without
    /// such a switch report an error; callers should only offer it when
    /// `InputChannel::has_instrument` is set.
    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "Instrument switch is not supported on this backend".into(),
        ))
    }

    /// Same linked-pair behaviour as [`Self::set_input_pad`], for the
    /// instrument switch.
    fn set_input_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_instrument(idx, on)?;
        let pair = idx / 2;
        if self.input_pair_linked(pair) {
            self.set_instrument(idx ^ 1, on)?;
        }
        Ok(())
    }

    /// Set the preamp gain (dB, 1 dB steps, see
    /// [`InputChannel::gain_max`]) for an input. Errors if the input
    /// type has no gain control.
    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error>;

    /// Sets input `idx`'s phantom power, respecting its pair's link
    /// state — same idea as [`Self::set_input_mute`]/[`Self::
    /// set_input_volume`], but `idx` alone is enough here (no separate
    /// `pair`/`which`): a linked pair only ever exposes ONE strip (the
    /// left/even channel), so the caller never needs to disambiguate
    /// which side was clicked the way Mute/Solo/Volume's own callers
    /// do when driven from a bare pair index.
    ///
    /// Previously missing entirely — every caller called [`Self::
    /// set_phantom`] directly, so toggling 48V on a linked strip only
    /// ever touched its own (left) channel, silently leaving the right
    /// channel's phantom power wherever it last was — found 2026-09-07
    /// (the user noticed AN1/2's 48V toggle wasn't actually affecting
    /// both physical inputs).
    fn set_input_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_phantom(idx, on)?;
        let pair = idx / 2;
        if self.input_pair_linked(pair) {
            self.set_phantom(idx ^ 1, on)?;
        }
        Ok(())
    }

    /// Same idea as [`Self::set_input_phantom`], for the -20dB pad.
    fn set_input_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.set_pad(idx, on)?;
        let pair = idx / 2;
        if self.input_pair_linked(pair) {
            self.set_pad(idx ^ 1, on)?;
        }
        Ok(())
    }

    /// Set the left/main preamp gain.  A linked pair keeps the right side
    /// independent: the left value is the linked control and the right
    /// value is retained.  Use [`Self::set_input_gain_right`] to change
    /// the right side.
    fn set_input_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.set_gain(idx, gain)
    }

    /// Set the three-value input Level (`-10 dBV`, `+4 dBu`, `LoGain`).
    /// Backends without a Level control fall back to the two-value
    /// sensitivity switch where one exists.
    fn set_input_level(&mut self, idx: usize, level: InputLevel) -> Result<(), Error> {
        match level {
            InputLevel::Minus10dBV => self.set_sensitivity(idx, Sensitivity::Minus10dBV),
            InputLevel::Plus4dBu => self.set_sensitivity(idx, Sensitivity::Plus4dBu),
            InputLevel::LoGain => Err(Error::InvalidChannel(format!(
                "input {idx} has no LoGain reference level on this backend"
            ))),
        }
    }

    /// The Level Range options one input offers: (name, raw code)
    /// per entry, in selector order. Empty when the backend offers
    /// no per-input Level Range picker for this input. The codes
    /// are the raw field values [`Self::set_ref_level`] accepts, so
    /// every name the picker shows is a value the setter accepts.
    fn input_level_options(&self, _idx: usize) -> Vec<(&'static str, u16)> {
        Vec::new()
    }

    /// AutoSet automatic gain reduction (UCX inputs 1/2).
    fn set_autoset(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "AutoSet is not supported on this backend".into(),
        ))
    }

    /// Apply a complete Compressor/Expander/Auto Level state to one
    /// hardware input or output.
    fn set_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        let _ = (channel, dynamics);
        Err(Error::InvalidChannel(
            "Dynamics are not supported on this backend".into(),
        ))
    }

    /// Apply the global Reverb block.
    fn set_reverb(&mut self, reverb: &Reverb) -> Result<(), Error> {
        let _ = reverb;
        Err(Error::InvalidChannel(
            "Reverb is not supported on this backend".into(),
        ))
    }

    /// Apply the global Echo block.
    fn set_echo(&mut self, echo: &Echo) -> Result<(), Error> {
        let _ = echo;
        Err(Error::InvalidChannel(
            "Echo is not supported on this backend".into(),
        ))
    }

    /// Per-output FX Return level in dB (`0xNN03`).
    fn set_fx_return(&mut self, output: usize, db: f32) -> Result<(), Error> {
        let _ = (output, db);
        Err(Error::InvalidChannel(
            "FX Return is not supported on this backend".into(),
        ))
    }

    /// Set the sample clock pitch/varispeed in percent (-5..+5, 0 = nominal).
    /// The 0x1B DDS quad shifts the device clock dynamically (the
    /// actual sample rate moves with the pitch). Stores the value as the
    /// host pitch setting.
    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error>;

    /// Write the clock pitch to the device without changing the stored host
    /// setting. The convenience path forces the nominal clock (0 %) while
    /// preserving the saved pro pitch, which returns on the Device path.
    /// Defaults to `set_pitch` for backends that do not distinguish the two.
    fn write_pitch_clock(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.set_pitch(pitch_percent)
    }

    /// Store the pitch host setting without writing the device clock. The
    /// slider stores the setting at once and writes the clock through the
    /// gated pitch reconcile, so a pitched clock waits for the IRQ
    /// re-prepare confirmation after a mode switch.
    fn store_pitch_setting(&mut self, pitch_percent: f32) {
        self.settings_mut().pitch_percent = pitch_percent.clamp(-5.0, 5.0);
    }

    /// Set the active sample rate in Hz. The proprietary USB backend
    /// does a mid-session `SET_INTERFACE` + stream restart; the ALSA
    /// backend and the mock leave it to the system (no-op). Errors on
    /// unsupported rates (e.g. 50 kHz).
    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        let _ = rate;
        Ok(())
    }

    /// The server-free idle device-rate write: no PCM owner may hold the
    /// device.  Returns the confirmed device rate.  The default refuses,
    /// so a backend without the command fails loudly instead of storing
    /// the requested rate as fact.
    fn set_sample_rate_idle(&mut self, _rate: u32) -> Result<u32, Error> {
        Err(Error::InvalidChannel(
            "this backend has no idle device-rate write".into(),
        ))
    }

    // ── §9 controls (decoded on Windows 2026-08-23; see PROTOCOL.md) ──
    // These default to an error so a backend that hasn't mapped them
    // fails loudly instead of silently doing nothing.

    /// Loopback on an output pair (bReq 0x15, one mono channel per side).
    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        let _ = (out, on);
        Err(Error::InvalidChannel(
            "Loopback is not supported on this backend".into(),
        ))
    }

    /// Loopback on one hardware output channel.  The UC can loop each of
    /// its 18 output blocks independently (`0x15`); backends where the
    /// control is genuinely per pair keep the pair behavior.
    fn set_loopback_channel(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        self.set_loopback(channel / 2, on)
    }

    /// MS-proc engage: mutes the AN2 crosspoints, restores the saved
    /// fader on disengage.
    fn set_ms_proc(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "MS proc is not supported on this backend".into(),
        ))
    }

    /// Toggle record enable on one hardware input.
    fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "Input record enable is not supported on this backend".into(),
        ))
    }

    /// Toggle M/S processing on a linked input pair.
    fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "Input M/S is not supported on this backend".into(),
        ))
    }

    /// Toggle M/S processing on a linked software-playback pair.
    fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "Playback M/S is not supported on this backend".into(),
        ))
    }

    /// Invert one software-playback channel's phase.  Playbacks have no
    /// DSP phase register; the packed backends store the flag and negate
    /// every matrix coefficient of that source (the FX send negates by
    /// the same flag).  Each side is independent, linked or split.
    fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "Playback phase is not supported on this backend".into(),
        ))
    }

    /// AN 1>2 toggle (0x17 wIdx=0x1000 flag).
    fn set_an12(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "AN 1>2 is not supported on this backend".into(),
        ))
    }

    /// The global output-mute enable switch. On the UCX this is the
    /// `0x3d01` word: while it is off the unit ignores every output mute.
    /// Backends without the word accept the call as a no-op, because
    /// their output mutes need no enable.
    fn set_output_mute_enable(&mut self, on: bool) -> Result<(), Error> {
        self.settings_mut().output_mute_enable = on;
        Ok(())
    }

    /// Write the active-monitor-pair word from the current assignments:
    /// on the UCX this is `0x3d00` naming the Speaker B pair while
    /// Speaker B is on and the Main pair while it is off. Backends
    /// without the word accept the call as a no-op.
    fn write_active_pair_word(&mut self) -> Result<(), Error> {
        Ok(())
    }

    /// Dim the Main Out by the configured amount, independent of its
    /// current master volume (disengage restores the pre-dim level).
    fn set_dim(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Dim is not supported on this backend".into(),
        ))
    }

    /// Dim the Main Out by `amount_db`, independent of its current master
    /// volume. Backends without a level-controlled Dim fall back to the
    /// fixed implementation above.
    fn set_dim_with(&mut self, on: bool, amount_db: f32) -> Result<(), Error> {
        let _ = amount_db;
        self.set_dim(on)
    }

    /// Apply the Control Room Recall listening level to Main Out.
    fn set_main_recall(&mut self, db: f32) -> Result<(), Error> {
        let _ = db;
        Err(Error::InvalidChannel(
            "Recall is not supported on this backend".into(),
        ))
    }

    /// Store the Control Room Recall amount without recalling.  The
    /// amount is host settings state; storing it changes no level.
    fn set_recall_amount(&mut self, db: f32) -> Result<(), Error> {
        self.settings_mut().recall_db = db;
        Ok(())
    }

    /// Control-room Assign: which hardware output pair is the Main Out, in
    /// internal pair order. `None` leaves the device's own choice alone.
    /// Measured as bit 1 of the output mode word (`0xNN02`).
    fn set_main_out(&mut self, pair: Option<usize>) -> Result<(), Error> {
        let _ = pair;
        Err(Error::InvalidChannel(
            "Assign is not supported on this backend".into(),
        ))
    }

    /// Control-room Assign for Main Out B: the second monitoring output.
    /// Measured as the same mode-word bit plus the control-room state word.
    fn set_main_out_b(&mut self, pair: Option<usize>) -> Result<(), Error> {
        let _ = pair;
        Err(Error::InvalidChannel(
            "Assign is not supported on this backend".into(),
        ))
    }

    /// Control-room Mute FX: the control-room outputs' FX return drops to
    /// silence while held. Measured as a level toggle, not a flag.
    fn set_mute_fx(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Mute FX is not supported on this backend".into(),
        ))
    }

    /// Control-room External Input: replace the Main Out and Speaker B
    /// submixes with the selected hardware input pair at `gain_db`, and set
    /// the monitor flag.  Releasing restores the normal matrix.
    fn set_external_input(
        &mut self,
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    ) -> Result<(), Error> {
        let _ = (on, source, gain_db);
        Err(Error::InvalidChannel(
            "External Input is not supported on this backend".into(),
        ))
    }

    /// The output pair that receives PFL / Cue monitoring.  `None` means
    /// the backend has no separate cue target.
    fn set_cue_target(&mut self, pair: Option<usize>) -> Result<(), Error> {
        let _ = pair;
        Err(Error::InvalidChannel(
            "cue target is not supported on this backend".into(),
        ))
    }

    /// PFL replaces Solo for input channels.  The input is routed
    /// pre-fader and at unity to the cue target while the source's normal
    /// sends are suppressed.
    fn set_pfl(&mut self, channel: ChannelId, on: bool) -> Result<(), Error> {
        self.set_solo(channel, on)
    }

    /// Clear every active PFL leaf except `keep` without releasing the cue
    /// target.  A backend whose PFL is a simple leaf keeps the default.
    fn clear_pfl_except(&mut self, keep: ChannelId) {
        let keep_linked = match keep {
            ChannelId::Input(index) => self.input_pair_linked(index / 2),
            ChannelId::Playback(index) => self.playback_linked(index / 2),
            ChannelId::Output(_) => false,
        };
        let mut active = Vec::new();
        for (index, input) in self.inputs().iter().enumerate() {
            if input.pfl {
                active.push(ChannelId::Input(index));
            }
        }
        for (index, playback) in self.playbacks().iter().enumerate() {
            if playback.pfl {
                active.push(ChannelId::Playback(index));
            }
        }
        for channel in active {
            if channel == keep {
                continue;
            }
            let same_pair = match (keep, channel) {
                (ChannelId::Input(a), ChannelId::Input(b)) => keep_linked && a / 2 == b / 2,
                (ChannelId::Playback(a), ChannelId::Playback(b)) => {
                    keep_linked && a / 2 == b / 2
                }
                _ => false,
            };
            if same_pair {
                continue;
            }
            let _ = self.set_pfl(channel, false);
        }
    }

    /// Select PFL mode and whether only one input may listen at a time.
    fn set_pfl_mode(&mut self, pfl: bool, exclusive: bool) -> Result<(), Error> {
        let _ = (pfl, exclusive);
        Err(Error::InvalidChannel(
            "PFL mode is not supported on this backend".into(),
        ))
    }

    /// Current Control-room Talkback state.
    fn talkback_active(&self) -> Option<bool> {
        None
    }

    /// Control-room Talkback switch.
    fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Talkback is not supported on this backend".into(),
        ))
    }

    /// Control-room Talkback switch with the source and dim values.
    ///
    /// Backends without a level-controlled Talkback path use the plain switch.
    fn set_talkback_with(
        &mut self,
        on: bool,
        config: &TalkbackConfig,
    ) -> Result<(), Error> {
        let _ = config;
        self.set_talkback(on)
    }

    /// Control-room Speaker B switch.
    fn set_speaker_b(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Speaker B is not supported on this backend".into(),
        ))
    }

    /// Control-room Mono Main Out.
    fn set_mono(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Mono is not supported on this backend".into(),
        ))
    }

    /// Link Speaker B to the Main Out level.
    fn set_speaker_b_linked(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "Speaker B link is not supported on this backend".into(),
        ))
    }

    /// EQ + D for record toggle (settings keepalive bit 6).
    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        let _ = on;
        Err(Error::InvalidChannel(
            "EQ + D for record is not supported on this backend".into(),
        ))
    }

    /// Optical Out format: `true` = SPDIF, `false` = ADAT (settings
    /// keepalive bit 10).
    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        let _ = spdif;
        Err(Error::InvalidChannel(
            "Optical Out format is not supported on this backend".into(),
        ))
    }

    /// Fireface 802 FS Optical 1 output format: `true` = SPDIF,
    /// `false` = ADAT (register `0x17` bit 0).
    fn set_optical1_format(&mut self, spdif: bool) -> Result<(), Error> {
        let _ = spdif;
        Err(Error::InvalidChannel(
            "Optical 1 output format is not supported on this backend".into(),
        ))
    }

    /// Fireface 802 FS Optical 2 output format field value:
    /// 0 = ADAT, 1 = AES, 2 = SPDIF (register `0x17` bit 1 for a
    /// nonzero value, register `0x10` bit 10 for AES).
    fn set_optical2_format(&mut self, format: u16) -> Result<(), Error> {
        let _ = format;
        Err(Error::InvalidChannel(
            "Optical 2 output format is not supported on this backend".into(),
        ))
    }

    /// Cue the mono output `channel` into the Cue/PFL target.
    ///
    /// `channel` is the device output channel, not the pair.  A linked pair
    /// cues its base channel; a split pair cues the selected side.  `false`
    /// releases the cue.  Exclusive across every output, same as solo:
    /// engaging Cue on one output releases the previous cue.
    fn set_cue(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        let _ = (channel, on);
        Err(Error::InvalidChannel(
            "CUE is not supported on this backend".into(),
        ))
    }

    /// The mono output channel whose submix is listened to through Cue/PFL.
    fn cue(&self) -> Option<usize> {
        None
    }

    /// Input-strip stereo link (the AN1/2 pair): `true` = linked (the
    /// default TotalMix state — gains/48V move together), `false` =
    /// split into individual AN1/AN2 buses. USB backend writes the
    /// 0x17 wIdx=0x1000 flag; ALSA/mock are no-ops.
    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        let _ = linked;
        Ok(())
    }

    // ── Output pair stereo link (bus grouping) ──────────────────────
    // TotalMix shows each hardware output pair as ONE linked stereo bus
    // by default (one fader/mute/solo drives both channels); the
    // "stereo" button on that bus splits it into two independently
    // controllable mono channels. Confirmed against hardware captures
    // that the toggle itself never writes to the device — only
    // `set_output_volume`/`set_output_mute`/`set_output_solo` below,
    // called for a fader/mute/solo action on the strip, need to know the
    // current link state. Assumes `ChannelId::Output(pair * 2 + which)`
    // addressing (one physical channel each), so every backend's
    // `outputs()` must lay out pairs contiguously in that order.

    /// Whether output pair `pair` (submix index, 0-based) is currently a
    /// linked stereo bus. `true` (linked) if `pair` has no explicit entry
    /// in `DeviceSettings::output_link` yet — TotalMix's own default.
    fn output_linked(&self, pair: usize) -> bool {
        self.settings()
            .output_link
            .get(pair)
            .copied()
            .unwrap_or(true)
    }

    /// Sets whether output pair `pair` is linked. Linking uses the left
    /// channel's mute state; on a backend without a balance register the two
    /// output volumes already encode the balance, so they stay independent.
    /// Splitting leaves them independent as well.
    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        if self.output_linked(pair) == linked {
            return Ok(());
        }
        let (left, right) = (pair * 2, pair * 2 + 1);
        let saved = self.outputs().get(left).cloned();
        {
            let v = &mut self.settings_mut().output_link;
            if v.len() <= pair {
                v.resize(pair + 1, true);
            }
            v[pair] = linked;
        }
        if linked {
            if let Some(saved) = saved {
                self.set_mute(ChannelId::Output(right), saved.mute)?;
                // The strip copies are best-effort: a backend without output
                // EQ or dynamics still links the pair.
                if let Some(eq) = saved.eq {
                    let _ = self.set_output_eq(right, &eq);
                }
                if let Some(dynamics) = saved.dynamics {
                    let _ = self.set_dynamics(ChannelId::Output(right), &dynamics);
                }
                let _ = self.set_fx_return(right, saved.fx_return_db);
            }
            self.fold_pair_sources(pair)?;
        } else {
            self.split_pair_sources(pair)?;
            self.reset_pair_block_balances(pair);
        }
        Ok(())
    }

    /// Materialise the per-block cells when an output pair is split.  A
    /// linked source pair keeps its send gain; a mono source feeds two mono
    /// destinations and takes the equal-power -3.01 dB law.
    fn split_pair_sources(&mut self, pair: usize) -> Result<(), Error> {
        let blocks = self.matrix_blocks_for_pair(pair);
        let mono = std::f32::consts::FRAC_1_SQRT_2;
        for i in 0..self.inputs().len() {
            let gain = self
                .volume(ChannelId::Input(i), pair)
                .unwrap_or(0.0);
            if gain <= 0.0 {
                continue;
            }
            let level = if self.input_pair_linked(i / 2) {
                gain
            } else {
                gain * mono
            };
            for &block in &blocks {
                self.set_matrix_cell(ChannelId::Input(i), block, level)?;
            }
        }
        for i in 0..self.playbacks().len() {
            let gain = self
                .volume(ChannelId::Playback(i), pair)
                .unwrap_or(0.0);
            if gain <= 0.0 {
                continue;
            }
            let level = if self.playback_linked(i / 2) {
                gain
            } else {
                gain * mono
            };
            for &block in &blocks {
                self.set_matrix_cell(ChannelId::Playback(i), block, level)?;
            }
        }
        Ok(())
    }

    /// Sets output pair `pair`'s volume — the entry point the UI should
    /// use for an output-strip fader drag instead of calling
    /// [`Self::set_volume`] directly. Linked: writes both channels of
    /// the pair to `volume`. Split: writes only `which` (0 = the pair's
    /// first/left channel, 1 = the second/right one).
    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.output_linked(pair) {
            self.set_volume(ChannelId::Output(l), 0, volume)?;
            self.set_volume(ChannelId::Output(r), 0, volume)?;
        } else {
            self.set_volume(ChannelId::Output(if which == 0 { l } else { r }), 0, volume)?;
        }
        Ok(())
    }

    /// Write the complete mixer state the device cannot report, for use
    /// after a saved state has been loaded into the model at connect.  The
    /// UC writes its 666 crosspoints, 18 output levels and loopback bank;
    /// the default leaves backends with a readable state untouched.
    fn write_full_mixer(&mut self) -> Result<(), Error> {
        Ok(())
    }

    /// Sets output pair `pair`'s mute, respecting its link state — same
    /// shape as [`Self::set_output_volume`].
    fn set_output_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.output_linked(pair) {
            self.set_mute(ChannelId::Output(l), mute)?;
            self.set_mute(ChannelId::Output(r), mute)?;
        } else {
            self.set_mute(ChannelId::Output(if which == 0 { l } else { r }), mute)?;
        }
        Ok(())
    }

    /// Sets output pair `pair`'s solo, respecting its link state — same
    /// shape as [`Self::set_output_volume`].
    fn set_output_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.output_linked(pair) {
            self.set_solo(ChannelId::Output(l), solo)?;
            self.set_solo(ChannelId::Output(r), solo)?;
        } else {
            self.set_solo(ChannelId::Output(if which == 0 { l } else { r }), solo)?;
        }
        Ok(())
    }

    // ── Input pair stereo link (bus grouping) ───────────────────────
    // Same generic display/control grouping as the output section above
    // — TotalMix shows a stereo-link button on every strip, not only the
    // AN1/2 mic pair. Deliberately separate from `input_link`/
    // `set_input_link`, which is the AN1/2-specific hardware preamp-link
    // flag (48V/gain bits physically written together for that one
    // pair) — this is the same pure-UI grouping `output_link` uses,
    // generalized to every input pair.

    /// Whether input pair `pair` is currently a linked stereo bus —
    /// same default-linked-if-unset semantics as [`Self::output_linked`].
    fn input_pair_linked(&self, pair: usize) -> bool {
        self.settings()
            .input_pair_link
            .get(pair)
            .copied()
            .unwrap_or(true)
    }

    /// Apply one complete EQ and low-cut state to an input channel.
    fn apply_input_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        self.set_eq_enabled(idx, eq.enabled)?;
        self.set_eq_low_cut_enabled(idx, eq.low_cut_enabled)?;
        self.set_eq_low_cut_freq(idx, eq.low_cut_freq_hz)?;
        self.set_eq_low_cut_slope(idx, eq.low_cut_slope_db_oct)?;
        for (band, settings) in eq.bands.iter().enumerate() {
            // The host alias Off encodes as Bell: a whole-EQ apply
            // (link copies, preset recall) can carry it from a
            // default or legacy band, and the per-band setter
            // accepts only register types.
            let band_type = if settings.band_type == EqBandType::Off {
                EqBandType::Bell
            } else {
                settings.band_type
            };
            self.set_eq_band_type(idx, band, band_type)?;
            self.set_eq_band_freq(idx, band, settings.freq_hz)?;
            self.set_eq_band_q(idx, band, settings.q)?;
            self.set_eq_band_gain(idx, band, settings.gain_db)?;
        }
        Ok(())
    }

    /// Rebuild the pan of one source pair for every destination after its
    /// link state changes.  A linked output pair carries the pair balance:
    /// centre when the source is linked, hard left/right when split.  A split
    /// output pair carries one pan per mono block: hard left/right for a
    /// linked source, and centre for a split source.
    fn refresh_source_pans(&mut self, left: ChannelId, right: ChannelId, linked: bool) {
        for output in 0..self.output_pair_count() {
            let blocks = self.matrix_blocks_for_pair(output);
            if self.output_linked(output) {
                let (l, r) = if linked { (0, 0) } else { (-100, 100) };
                let _ = self.set_pan(left, output, l);
                let _ = self.set_pan(right, output, r);
            } else if linked {
                for channel in [left, right] {
                    let _ = self.set_pair_block_balance(channel, blocks[0], -100);
                    let _ = self.set_pair_block_balance(channel, blocks[1], 100);
                }
            } else {
                for channel in [left, right] {
                    let _ = self.set_pair_block_balance(channel, blocks[0], 0);
                    let _ = self.set_pair_block_balance(channel, blocks[1], 0);
                }
            }
        }
    }

    /// Sets whether input pair `pair` is linked. Linking uses the left
    /// channel as the preamp reference and keeps both channel volumes; the
    /// linked balance is derived from those volumes. Splitting sets the two
    /// mono pans hard-left and hard-right.
    fn set_input_pair_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        let (left, right) = (pair * 2, pair * 2 + 1);
        // The derived pan rebuild is transition-gated: a link write that
        // keeps the value is a no-op, as in the host setter.
        if self.input_pair_linked(pair) == linked {
            return Ok(());
        }
        {
            let v = &mut self.settings_mut().input_pair_link;
            if v.len() <= pair {
                v.resize(pair + 1, true);
            }
            v[pair] = linked;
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

    /// Sets input pair `pair`'s volume (into submix `output`), respecting
    /// its link state — same shape as [`Self::set_output_volume`], with
    /// an extra `output` (submix bus) parameter since inputs route into
    /// one of several buses, unlike an output's single master.
    fn set_input_volume(
        &mut self,
        pair: usize,
        which: usize,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.input_pair_linked(pair) {
            let target = volume.clamp(0.0, 2.0);
            let block = self.matrix_blocks_for_pair(output)[0];
            let left = self.volume(ChannelId::Input(l), output)?;
            let right = self.volume(ChannelId::Input(r), output)?;
            let peak = left.max(right);
            // The balance shown while the fader is up is the current
            // channel difference; at 0 the stored value is all that is left.
            let current = output_balance_from_volumes(left, right);
            let stored = self
                .inputs()
                .get(l)
                .and_then(|channel| channel.balance.get(block))
                .copied()
                .unwrap_or(current);
            let (left, right) = if peak > 0.0 {
                // The linked fader is a relative dB trim: scale both
                // channels by the same factor so their difference stays.
                let gain = target / peak;
                (left * gain, right * gain)
            } else if target > 0.0 {
                // The fader was at 0; the stored balance survives there.
                output_balance_to_volumes(target, stored)
            } else {
                (0.0, 0.0)
            };
            self.set_volume(ChannelId::Input(l), output, left)?;
            self.set_volume(ChannelId::Input(r), output, right)?;
            // A fader move must not erase the balance when it lands on 0.
            let balance = if peak > 0.0 { current } else { stored };
            if let Some(channel) = self.inputs_mut().get_mut(l) {
                ensure_balance_len(&mut channel.balance, block);
                channel.balance[block] = balance;
            }
            if let Some(channel) = self.inputs_mut().get_mut(r) {
                ensure_balance_len(&mut channel.balance, block);
                channel.balance[block] = balance;
            }
        } else {
            self.set_volume(
                ChannelId::Input(if which == 0 { l } else { r }),
                output,
                volume,
            )?;
        }
        Ok(())
    }

    /// Sets the linked balance of input pair `pair` into submix `output`.
    /// The pair level is the louder channel; the quieter side is
    /// attenuated, exactly as [`output_balance_to_volumes`] does for an
    /// output pair.
    fn set_input_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        let left = self.volume(ChannelId::Input(l), output)?;
        let right = self.volume(ChannelId::Input(r), output)?;
        let (left, right) = output_balance_to_volumes(left.max(right), balance);
        let block = self.matrix_blocks_for_pair(output)[0];
        if let Some(channel) = self.inputs_mut().get_mut(l) {
            ensure_balance_len(&mut channel.balance, block);
            channel.balance[block] = balance;
        }
        if let Some(channel) = self.inputs_mut().get_mut(r) {
            ensure_balance_len(&mut channel.balance, block);
            channel.balance[block] = balance;
        }
        self.set_volume(ChannelId::Input(l), output, left)?;
        self.set_volume(ChannelId::Input(r), output, right)?;
        Ok(())
    }

    /// Sets input pair `pair`'s mute, respecting its link state.
    fn set_input_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.input_pair_linked(pair) {
            self.set_mute(ChannelId::Input(l), mute)?;
            self.set_mute(ChannelId::Input(r), mute)?;
        } else {
            self.set_mute(ChannelId::Input(if which == 0 { l } else { r }), mute)?;
        }
        Ok(())
    }

    /// Sets input pair `pair`'s solo, respecting its link state.
    fn set_input_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.input_pair_linked(pair) {
            self.set_solo(ChannelId::Input(l), solo)?;
            self.set_solo(ChannelId::Input(r), solo)?;
        } else {
            self.set_solo(ChannelId::Input(if which == 0 { l } else { r }), solo)?;
        }
        Ok(())
    }

    // ── Playback pair stereo link (bus grouping) ────────────────────
    // Same concept again, but there's no new settings field: a playback
    // pair's link state IS `PlaybackChannel::split`, inverted (`split`
    // already exists, per-channel, and is the real state
    // `RmeDevice::set_stereo_split` writes — duplicating it in
    // `DeviceSettings` would just risk the two disagreeing).

    /// Whether playback pair `pair` is currently linked — reads
    /// `!playbacks[pair*2].split` (both channels of a pair always carry
    /// the same flag, see `set_stereo_split`'s own implementations).
    fn playback_linked(&self, pair: usize) -> bool {
        !self
            .playbacks()
            .get(pair * 2)
            .map(|p| p.split)
            .unwrap_or(false)
    }

    /// Sets whether playback pair `pair` is linked — the inverse of
    /// [`Self::set_stereo_split`], which already writes both channels.
    fn set_playback_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        // A link write that keeps the value does not rebuild the pans.
        if self.playback_linked(pair) == linked {
            return Ok(());
        }
        let (left, right) = (pair * 2, pair * 2 + 1);
        let saved = self.playbacks().get(left).cloned();
        self.set_stereo_split(pair * 2, !linked)?;

        if linked {
            if let Some(saved) = saved {
                // Linking keeps the two channel volumes.  The linked fader
                // shows the louder one and moves both by the same dB
                // offset, so copying the left volume here would destroy the
                // split levels.  The strip fields do copy even-to-odd, as
                // in the reference join mirror.
                self.set_mute(ChannelId::Playback(right), saved.mute)?;
                self.set_solo(ChannelId::Playback(right), saved.solo)?;
                if let Some(right_ch) = self.playbacks_mut().get_mut(right) {
                    right_ch.phase = saved.phase;
                    right_ch.pfl = saved.pfl;
                    right_ch.record = saved.record;
                    right_ch.ms_proc = saved.ms_proc;
                    right_ch.trim = saved.trim;
                    right_ch.fx_send_db = saved.fx_send_db;
                    right_ch.rev_return_db = saved.rev_return_db;
                    right_ch.gain_value = saved.gain_value;
                    right_ch.talkback_select = saved.talkback_select;
                }
            }
        }

        // The linked balance is derived from the two channel volumes.  A
        // linked source centres the balance; a split source is hard
        // left/right on a linked destination and centred on a split
        // destination.
        self.refresh_source_pans(ChannelId::Playback(left), ChannelId::Playback(right), linked);
        Ok(())
    }

    /// Sets playback pair `pair`'s volume (into submix `output`),
    /// respecting its link state — same shape as
    /// [`Self::set_input_volume`].
    fn set_playback_volume(
        &mut self,
        pair: usize,
        which: usize,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.playback_linked(pair) {
            let target = volume.clamp(0.0, 2.0);
            let block = self.matrix_blocks_for_pair(output)[0];
            let left = self.volume(ChannelId::Playback(l), output)?;
            let right = self.volume(ChannelId::Playback(r), output)?;
            let peak = left.max(right);
            let current = output_balance_from_volumes(left, right);
            let stored = self
                .playbacks()
                .get(l)
                .and_then(|channel| channel.balance.get(block))
                .copied()
                .unwrap_or(current);
            let (left, right) = if peak > 0.0 {
                // The linked fader is a relative dB trim: scale both
                // channels by the same factor so their difference stays.
                let gain = target / peak;
                (left * gain, right * gain)
            } else if target > 0.0 {
                output_balance_to_volumes(target, stored)
            } else {
                (0.0, 0.0)
            };
            self.set_volume(ChannelId::Playback(l), output, left)?;
            self.set_volume(ChannelId::Playback(r), output, right)?;
            let balance = if peak > 0.0 { current } else { stored };
            if let Some(channel) = self.playbacks_mut().get_mut(l) {
                ensure_balance_len(&mut channel.balance, block);
                channel.balance[block] = balance;
            }
            if let Some(channel) = self.playbacks_mut().get_mut(r) {
                ensure_balance_len(&mut channel.balance, block);
                channel.balance[block] = balance;
            }
        } else {
            self.set_volume(
                ChannelId::Playback(if which == 0 { l } else { r }),
                output,
                volume,
            )?;
        }
        Ok(())
    }

    /// Sets the linked balance of playback pair `pair` into submix
    /// `output`; the pair level is the louder channel.
    fn set_playback_balance(
        &mut self,
        pair: usize,
        output: usize,
        balance: i8,
    ) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        let left = self.volume(ChannelId::Playback(l), output)?;
        let right = self.volume(ChannelId::Playback(r), output)?;
        let (left, right) = output_balance_to_volumes(left.max(right), balance);
        let block = self.matrix_blocks_for_pair(output)[0];
        if let Some(channel) = self.playbacks_mut().get_mut(l) {
            ensure_balance_len(&mut channel.balance, block);
            channel.balance[block] = balance;
        }
        if let Some(channel) = self.playbacks_mut().get_mut(r) {
            ensure_balance_len(&mut channel.balance, block);
            channel.balance[block] = balance;
        }
        self.set_volume(ChannelId::Playback(l), output, left)?;
        self.set_volume(ChannelId::Playback(r), output, right)?;
        Ok(())
    }

    /// Sets playback pair `pair`'s mute, respecting its link state.
    fn set_playback_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.playback_linked(pair) {
            self.set_mute(ChannelId::Playback(l), mute)?;
            self.set_mute(ChannelId::Playback(r), mute)?;
        } else {
            self.set_mute(ChannelId::Playback(if which == 0 { l } else { r }), mute)?;
        }
        Ok(())
    }

    /// Sets playback pair `pair`'s solo, respecting its link state.
    fn set_playback_solo(&mut self, pair: usize, which: usize, solo: bool) -> Result<(), Error> {
        let (l, r) = (pair * 2, pair * 2 + 1);
        if self.playback_linked(pair) {
            self.set_solo(ChannelId::Playback(l), solo)?;
            self.set_solo(ChannelId::Playback(r), solo)?;
        } else {
            self.set_solo(ChannelId::Playback(if which == 0 { l } else { r }), solo)?;
        }
        Ok(())
    }

    /// Trim (T) for an input or software playback channel, in dB:
    /// 0 to -65, where a negative value attenuates every send of the
    /// channel.  The value lives in the mixer model and is applied when a
    /// send is written; there is no device register for it.
    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        let _ = (channel, db);
        Ok(())
    }

    /// Phase Ø invert for an input (bitwise-NOT of its crosspoints).
    /// Execute one protocol binding through this backend's writing
    /// machine. The default rejects: backends without a machine keep
    /// their named setters, and callers fall back to them only where
    /// the binding's wire form says to.
    fn apply_binding(
        &mut self,
        _binding: &FieldBinding,
        _channel: ChannelId,
        _dest: Option<u8>,
        _scalar: Scalar,
    ) -> Result<(), Error> {
        Err(Error::InvalidChannel(
            "binding machine is not supported on this backend".into(),
        ))
    }

    fn set_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let _ = (idx, invert);
        Err(Error::InvalidChannel(
            "Phase is not supported on this backend".into(),
        ))
    }

    /// Phase invert on the right side of an input pair (`NN06 + 0x100`).
    /// The left side is [`Self::set_phase`].
    fn set_input_phase_right(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let _ = (idx, invert);
        Err(Error::InvalidChannel(
            "Right input phase is not supported on this backend".into(),
        ))
    }

    /// Right-side preamp gain of an input pair (`NN07 + 0x100`).  The
    /// right side stays independent of [`Self::set_input_gain`] even while
    /// the pair is linked.
    fn set_input_gain_right(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        let _ = (idx, gain);
        Err(Error::InvalidChannel(
            "Right input gain is not supported on this backend".into(),
        ))
    }

    /// Phase invert for one hardware output channel (`base + 0x07` for the
    /// left side, `base + 0x107` for the right).
    fn set_output_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let _ = (idx, invert);
        Err(Error::InvalidChannel(
            "Output phase is not supported on this backend".into(),
        ))
    }

    /// Mark one hardware output as a Talkback receiver.
    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        let _ = (output, on);
        Err(Error::InvalidChannel(
            "Talkback receive is not supported on this backend".into(),
        ))
    }

    /// Exclude one hardware output from Trim Gain changes.  Host-side: no
    /// device register, the trim factor is 1 for sends into this output.
    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "No Trim is not supported on this backend".into(),
        ))
    }

    /// FX send level in dB (-65..0, 0 = max send). Backends whose send is
    /// one global control use this one; per-channel backends implement
    /// [`Self::set_channel_fx_send`].
    fn set_fx_send(&mut self, db: f32) -> Result<(), Error> {
        let _ = db;
        Err(Error::InvalidChannel(
            "FX send is not supported on this backend".into(),
        ))
    }

    /// Per-channel FX send level in dB (-65..0, 0 = max send). Inputs write
    /// `NN01` in 0.1 dB; playbacks write the `0x47A0` family linearly.
    fn set_channel_fx_send(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        let _ = (channel, db);
        Err(Error::InvalidChannel(
            "FX send is not supported on this backend".into(),
        ))
    }

    /// Stereo-split a playback strip (its AN1/2 crosspoints are
    /// rewritten to 0x2000/0x0000 split-mono instead of the -6 dB pair).
    fn set_stereo_split(&mut self, pb: usize, split: bool) -> Result<(), Error> {
        let _ = (pb, split);
        Err(Error::InvalidChannel(
            "Stereo split is not supported on this backend".into(),
        ))
    }

    /// Stereo width (-1..+1, 0 = normal).
    fn set_width(&mut self, width: f32) -> Result<(), Error> {
        let _ = width;
        Err(Error::InvalidChannel(
            "Width is not supported on this backend".into(),
        ))
    }

    /// Per-channel stereo width (-1..+1, +1 = full stereo): the pair's 2x2
    /// send matrix is rewritten for every routing with a live send.
    fn set_channel_width(&mut self, channel: ChannelId, width: f32) -> Result<(), Error> {
        let _ = (channel, width);
        Err(Error::InvalidChannel(
            "Channel width is not supported on this backend".into(),
        ))
    }

    /// Ref level code (Instr 3/4) as the raw state word (bits 2-3).
    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        let _ = (idx, raw);
        Err(Error::InvalidChannel(
            "Ref level is not supported on this backend".into(),
        ))
    }

    // ── Hardware DSP EQ (3-band + low cut, analog inputs only) ──────
    // The device DSP does the biquad math — these just carry the plain
    // freq/Q/gain/type parameters, see `channel::InputEq`.

    /// Enable/bypass an input's EQ strip. Errors if the input has no
    /// EQ (only the 4 analog inputs do — see [`InputChannel::eq`]).
    fn set_eq_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Set one band's filter type (`band` is 0-2 for bands 1-3).
    fn set_eq_band_type(
        &mut self,
        idx: usize,
        band: usize,
        band_type: EqBandType,
    ) -> Result<(), Error> {
        let _ = (idx, band, band_type);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Set one band's center/corner frequency (20-20000 Hz).
    fn set_eq_band_freq(&mut self, idx: usize, band: usize, freq_hz: u16) -> Result<(), Error> {
        let _ = (idx, band, freq_hz);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Set one band's Q factor (0.05-10.0).
    fn set_eq_band_q(&mut self, idx: usize, band: usize, q: f32) -> Result<(), Error> {
        let _ = (idx, band, q);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Set one band's gain (-24.0..+24.0 dB).
    fn set_eq_band_gain(&mut self, idx: usize, band: usize, gain_db: f32) -> Result<(), Error> {
        let _ = (idx, band, gain_db);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Enable/disable the low-cut filter independently of the main EQ.
    fn set_eq_low_cut_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let _ = (idx, on);
        Err(Error::InvalidChannel(
            "low cut is not supported on this backend".into(),
        ))
    }

    /// Set the low-cut filter's corner frequency (20-20000 Hz).
    fn set_eq_low_cut_freq(&mut self, idx: usize, freq_hz: u16) -> Result<(), Error> {
        let _ = (idx, freq_hz);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Set the low-cut filter's slope (6, 12, 18, or 24 dB/octave).
    fn set_eq_low_cut_slope(&mut self, idx: usize, slope_db_oct: u8) -> Result<(), Error> {
        let _ = (idx, slope_db_oct);
        Err(Error::InvalidChannel(
            "EQ is not supported on this backend".into(),
        ))
    }

    /// Apply a complete EQ/low-cut state to one hardware output.  Backends
    /// without output DSP leave this unsupported; the GUI only shows the
    /// EQ trigger when `OutputChannel::eq` is `Some`.
    fn set_output_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        let _ = (idx, eq);
        Err(Error::InvalidChannel(
            "output EQ is not supported on this backend".into(),
        ))
    }

    /// Apply a complete RoomEQ state to one hardware output (the
    /// packed-class output-DSP block, fields `0x35`..`0x54`).
    /// Backends without that block leave this unsupported; the
    /// link recorder translates it to output records instead.
    fn set_room_eq(&mut self, idx: usize, room: &RoomEq) -> Result<(), Error> {
        let _ = (idx, room);
        Err(Error::InvalidChannel(
            "Room EQ is not supported on this backend".into(),
        ))
    }

    /// Set one output's delay in milliseconds (output-DSP field
    /// `0x36`).  Backends without that block leave this unsupported;
    /// the link recorder translates it to an output record instead.
    fn set_output_delay_ms(&mut self, idx: usize, ms: f32) -> Result<(), Error> {
        let _ = (idx, ms);
        Err(Error::InvalidChannel(
            "output delay is not supported on this backend".into(),
        ))
    }

    /// Set one output's channel-gain slot (field `0x0005`): the
    /// RoomEQ volume calibration in dB on a RoomEQ output, the
    /// plain channel gain elsewhere.  Backends without the slot
    /// leave this unsupported; the link recorder translates it to
    /// an output record instead.
    fn set_output_gain_value(&mut self, idx: usize, v: f32) -> Result<(), Error> {
        let _ = (idx, v);
        Err(Error::InvalidChannel(
            "output gain value is not supported on this backend".into(),
        ))
    }

    /// Set input sensitivity (+4dBu / -10dBV). Errors if the input
    /// type has no sensitivity switch (only Instrument inputs do).
    fn set_sensitivity(&mut self, idx: usize, sensitivity: Sensitivity) -> Result<(), Error>;

    // NOTE: `set_spdif_enabled`/`_emphasis`/`_professional` lived here
    // until 2026-09-12. They mapped to `IEC958 Switch`/`Emphasis`/`Pro
    // Mask` — generic controls `snd-usb-audio` synthesizes for any
    // class-compliant device with an S/PDIF endpoint, *not* Babyface
    // Pro features: RME's own Fireface USB Settings dialog for this
    // card exposes no such options (see `PROTOCOL.md`'s captured UI
    // reference), and the strings never appear in any Windows capture.
    // The card's real optical/SPDIF control is `set_optical_out_format`
    // below. If a future device profile genuinely needs AES channel
    // status (the bigger Fireface units do), add it back deliberately
    // rather than resurrecting these.

    /// Set the sample clock source. `source` must be one of
    /// `DeviceSettings::clock_sources`; errors otherwise.
    fn set_clock_source(&mut self, source: &str) -> Result<(), Error>;

    // ── Scene / snapshot ────────────────────────────────────────

    /// Read the full hardware state into a [`Scene`].
    fn capture_scene(&self) -> Scene;

    /// Re-read the device-settings group (options word and
    /// switches/references) as a readable snapshot. Backends without
    /// that readback return `None`. A failed or short read is
    /// an error; callers must not compare from partial settings.
    fn readable_device_settings(
        &mut self,
    ) -> Result<Option<crate::fireface::device::ReadableState>, Error> {
        let _ = self;
        Ok(None)
    }

    /// Apply a previously captured [`Scene`] to the hardware.
    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error>;

    // ── Polling ─────────────────────────────────────────────────

    /// Process pending ALSA events (e.g. hardware state changes).
    /// Should be called periodically from the UI event loop.
    fn poll_events(&mut self) -> Result<(), Error>;

    // ── Startup state capture ───────────────────────────────────

    /// Begin a pre-connect state capture.
    ///
    /// A device that can report its stored state returns `true`; the caller
    /// polls [`Self::poll_events`] until [`Self::connect_capture_pending`] is
    /// false, then reads [`Self::connect_capture_words`].  The capture is
    /// requested before any scene write.
    fn begin_connect_capture(&mut self) -> Result<bool, Error> {
        Ok(false)
    }

    /// Whether the pre-connect capture still needs event polling.
    fn connect_capture_pending(&self) -> bool {
        false
    }

    /// The captured pre-connect words, empty when the device has no capture.
    fn connect_capture_words(&self) -> std::collections::HashMap<u16, u16> {
        std::collections::HashMap::new()
    }

    /// Wait for the next capture progress opportunity. A backend whose
    /// events arrive on a blocking transport waits on the transport
    /// here; the default does nothing. This wait is pacing, never
    /// synchronization: capture completion is decided by the backend's
    /// own ground truth (`connect_capture_pending`), not by elapsed
    /// time.
    fn wait_for_connect_capture(&mut self) -> Result<(), Error> {
        let _ = self;
        Ok(())
    }

    /// The liveness bound on one capture, when the backend's class
    /// states one. Reaching it ends the wait with the words collected
    /// so far; the caller decides completeness from those words. The
    /// bound accepts nothing and proves nothing. `None` states no
    /// bound: the loop then ends only on ground truth or a transport
    /// error.
    fn capture_outer_bound(&self) -> Option<std::time::Duration> {
        None
    }

    /// Request the pre-connect capture and collect it in full, before
    /// any state write. `None` when the backend has no capture. The
    /// loop ends on the backend's completion ground truth, on a
    /// transport error, or when the class liveness bound is reached
    /// (the words collected so far are returned incomplete). No fixed
    /// delay decides completion.
    fn capture_connect_state(
        &mut self,
    ) -> Result<Option<std::collections::HashMap<u16, u16>>, Error> {
        if !self.begin_connect_capture()? {
            return Ok(None);
        }
        let bound = self.capture_outer_bound();
        let started = std::time::Instant::now();
        while self.connect_capture_pending() {
            self.poll_events()?;
            if self.connect_capture_pending() {
                if bound.is_some_and(|limit| started.elapsed() >= limit) {
                    break;
                }
                self.wait_for_connect_capture()?;
            }
        }
        Ok(Some(self.connect_capture_words()))
    }

    /// The class-decoded dump of the last pre-connect capture, raw
    /// stream included.  `None` when the backend keeps no decoded
    /// capture; callers fall back to decoding the word map, which
    /// collapses the packed classes' shared-address matrix halves.
    fn decoded_connect_dump(&self) -> Option<crate::fireface::dump::DecodedDump> {
        None
    }

    // ── Meters ───────────────────────────────────────────────────

    /// Current input meter levels (0.0-1.0 of full scale, one entry per
    /// hardware input channel), or `None` if the backend provides no
    /// meters (e.g. the ALSA class-compliant path).
    ///
    /// Draining: each call returns the levels accumulated since the
    /// previous call, so the UI should poll it **once per tick** (not
    /// once per channel) — a second call in the same tick returns
    /// zeros.
    fn meters(&self) -> Option<Vec<f32>> {
        None
    }

    /// Current playback meter levels, one per software playback channel.
    fn playback_meters(&self) -> Option<Vec<f32>> {
        None
    }

    /// Current output meter levels, one per hardware output channel.
    fn output_meters(&self, post: bool) -> Option<Vec<f32>> {
        let _ = post;
        None
    }

    /// Input meter readings: true RMS, peak and over, one per hardware
    /// input. `None` when the backend has no separate peak feed; the caller
    /// then uses [`Self::meters`] for both levels.
    fn input_meter_readings(&self) -> Option<Vec<MeterReading>> {
        None
    }

    /// Playback meter readings, one per software playback channel.
    fn playback_meter_readings(&self) -> Option<Vec<MeterReading>> {
        None
    }

    /// Post-effects input meter readings: true RMS, peak and over, one per
    /// hardware input, from the backend's post-effects tap.  `None` when
    /// the backend has no separate post-effects tap; the Post FX meter
    /// switch is then not offered.
    fn input_meter_readings_post(&self) -> Option<Vec<MeterReading>> {
        None
    }

    /// Output meter readings, one per hardware output channel.
    fn output_meter_readings(&self, post: bool) -> Option<Vec<MeterReading>> {
        let _ = post;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_word_decodes_the_high_word_of_a_little_endian_reply() {
        assert_eq!(decode_revision_word(&[0x03, 0x00, 0x02, 0x00]), Some(2));
        assert_eq!(
            decode_revision_word(&[0x03, 0x00, 0xc8, 0x00, 0x99]),
            Some(200)
        );
    }

    #[test]
    fn revision_word_rejects_zero_and_short_replies() {
        assert_eq!(decode_revision_word(&[0, 0, 0, 0]), None);
        assert_eq!(decode_revision_word(&[0x03, 0x00]), None);
        assert_eq!(decode_revision_word(&[]), None);
    }

    #[test]
    fn db_to_linear_carries_the_minus_65_to_plus_6_law() {
        assert_eq!(db_to_linear(-65.0), 0.0);
        assert_eq!(db_to_linear(-300.0), 0.0);
        assert_eq!(db_to_linear(6.0), 2.0);
        assert_eq!(db_to_linear(12.0), 2.0);
        assert_eq!(db_to_linear(0.0), 1.0);
        assert!((db_to_linear(-20.0) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn linked_output_volumes_silences_a_silent_side() {
        let (left, right) = linked_output_volumes(1.0, 1.0, 0.0, 0);
        assert_eq!(left, 1.0);
        assert_eq!(right, 0.0);
    }
}
