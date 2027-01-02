//! Mock implementation of [`RmeDevice`] for development and testing.
//!
//! [`MockDevice`] simulates a supported Fireface entirely in memory,
//! without any ALSA or hardware interaction.
//!
//! Use `--mock` to run the TUI/GUI without a physical device:
//! ```bash
//! cargo run -p totalcontrol-gui -- --mock
//! ```
//! The default simulation is the Fireface UCX. `--mock-uc` simulates the
//! reduced UC surface: same in-memory device, but with the UC's topology and
//! capability set.

use rand::Rng;

use crate::capabilities::DeviceCapabilities;
use crate::channel::*;
use crate::device::{DeviceSettings, RmeDevice};
use crate::error::Error;
use crate::profiles::babyface_classic::PROFILE as CLASSIC_PROFILE;
use crate::profiles::babyface_pro::PROFILE as BFPRO_PROFILE;
use crate::profiles::babyface_pro_fx::PROFILE as BFPROFX_PROFILE;
use crate::profiles::digiface_aes::PROFILE as DIGIFACE_AES_PROFILE;
use crate::profiles::digiface_dante::PROFILE as DIGIFACE_DANTE_PROFILE;
use crate::profiles::digiface_ravenna::PROFILE as DIGIFACE_RAVENNA_PROFILE;
use crate::profiles::digiface_usb::PROFILE as DIGIFACE_PROFILE;
use crate::profiles::fireface_802::PROFILE as FIREFFACE802_PROFILE;
use crate::profiles::madiface_pro::PROFILE as MADIFACE_PRO_PROFILE;
use crate::profiles::madiface_usb::PROFILE as MADIFACE_USB_PROFILE;
use crate::profiles::multiface_dante::PROFILE as MULTIFACE_DANTE_PROFILE;
use crate::profiles::multiface_iii::PROFILE as MULTIFACE_III_PROFILE;
use crate::profiles::uc_ii::PROFILE as UCII_PROFILE;
use crate::profiles::ufx_plus::PROFILE as UFXPLUS_PROFILE;
use crate::profiles::uc::PC as UC_PROFILE;
use crate::profiles::ucx::IF0 as UCX_PROFILE;
use crate::profiles::ucx_ii::PROFILE as UCXII_PROFILE;
use crate::profiles::ufx::PROFILE as UFX_PROFILE;
use crate::profiles::ufx_ii::PROFILE as UFXII_PROFILE;
use crate::profiles::ufx_iii::PROFILE as UFXIII_PROFILE;
use crate::scene::Scene;

// ── Main struct ─────────────────────────────────────────────────

/// A simulated Fireface that works without any hardware.
///
/// All state is kept in memory. Every operation succeeds immediately.
/// Use this to develop or test UI code without a physical RME device.
/// Topology (channel counts/names/types) comes from the same
/// [`DeviceProfile`](crate::profile::DeviceProfile) as the real backend, so
/// the two can't drift apart.
pub struct MockDevice {
    model_name: String,
    /// Topology this mock was built from: the Fireface UCX by default,
    /// or the Fireface UC for `--mock-uc`.
    profile: &'static crate::profile::DeviceProfile,

    /// The unit's capability set, so the gated UI (EQ, dynamics, FX, the
    /// Control Room) can be exercised without the hardware.
    capabilities: DeviceCapabilities,
    inputs: Vec<InputChannel>,
    playbacks: Vec<PlaybackChannel>,
    outputs: Vec<OutputChannel>,
    settings: DeviceSettings,
    /// The Control Room Talkback switch state.  It is momentary host state,
    /// not a saved mixer leaf.
    talkback_active: bool,
    input_meters: Vec<f32>,
    playback_meters: Vec<f32>,
    tick: u64,
    /// Whether this mock answers as a device that speaks RME's own protocol
    /// (see `RmeDevice::protocol_features`). Seeded from `TOTALCONTROL_MOCK_CC`
    /// (any value, even empty) so the gated UI can be looked at without a
    /// class-compliant card, and flippable at runtime for tests.
    protocol_features: bool,
    /// Whether this mock answers as a device that is still plugged in
    /// (see `RmeDevice::is_connected`). Seeded from
    /// `TOTALCONTROL_MOCK_DISCONNECT` so the disconnected chip can be looked at
    /// without unplugging anything, and flippable at runtime for tests.
    connected: bool,
    /// Per-cell gains written through `set_matrix_cell`, for the split-output
    /// matrix model. The pair volumes remain the defaults.
    matrix_overrides: std::collections::HashMap<(ChannelId, usize), f32>,
    /// Source fader gains written for one side of a split destination.
    split_source_faders: std::collections::HashMap<(ChannelId, usize), f32>,
    /// Coefficients written through `set_matrix_coefficient`.  These reach
    /// the DSP only; they do not change the stored cells.
    main_coefficients: std::collections::HashMap<(ChannelId, usize), f32>,
    /// Solo state scoped to one output pair (submix).
    soloed_at: std::collections::HashSet<(ChannelId, usize)>,
    /// Matrix cells silenced by an enabled mute group.  The stored send
    /// level stays in `volumes`/`matrix_overrides`; this is only the
    /// effective-send override.
    cell_mutes: std::collections::HashSet<(ChannelId, usize)>,
    /// The actual clock pitch, distinct from the stored host setting
    /// (`settings.pitch_percent`). `write_pitch_clock` moves this without
    /// touching the saved setting, mirroring the Fireface backend.
    clock_pitch: f32,
    /// Front-panel moves queued while the host was away, as the real
    /// backend's event drain reports them. Only `simulate_*` writes here.
    drained_gains: std::collections::HashMap<usize, u32>,
    drained_volumes: std::collections::HashMap<usize, f32>,
}

impl MockDevice {
    fn mock_dynamics_field(
        &mut self,
        input: usize,
        mutate: impl Fn(&mut Dynamics),
    ) -> Result<(), Error> {
        let Some(d) = self
            .inputs
            .get_mut(input)
            .and_then(|channel| channel.dynamics.as_mut())
        else {
            return Err(Error::InvalidChannel(format!(
                "input {input} has no dynamics"
            )));
        };
        mutate(d);
        let copy = *d;
        self.set_dynamics(ChannelId::Input(input), &copy)
    }
    /// Whether this in-memory device is the UCX rather than the UC.
    pub fn is_ucx(&self) -> bool {
        matches!(
            self.profile.id,
            crate::profile::ProfileId::UcxIf0 | crate::profile::ProfileId::UcxIf5
        )
    }

    /// The actual clock pitch (test accessor), distinct from the saved setting.
    pub fn clock_pitch(&self) -> f32 {
        self.clock_pitch
    }

    /// The last coefficient written through `set_matrix_coefficient`.
    pub fn main_coefficient(&self, channel: ChannelId, block: usize) -> Option<f32> {
        self.main_coefficients.get(&(channel, block)).copied()
    }

    /// The split-destination source fader gain written for one channel/block.
    pub fn split_source_fader(&self, channel: ChannelId, block: usize) -> Option<f32> {
        self.split_source_faders.get(&(channel, block)).copied()
    }

    /// Whether this in-memory device is the Fireface UC.
    pub fn is_uc(&self) -> bool {
        matches!(
            self.profile.id,
            crate::profile::ProfileId::UcPc | crate::profile::ProfileId::UcAp
        )
    }

    /// Whether this in-memory device is the Babyface-classic.
    pub fn is_babyface_classic(&self) -> bool {
        self.profile.id == crate::profile::ProfileId::BabyfaceClassic
    }

    /// Whether output balance is derived from the two channel volumes
    /// instead of read from a balance register. Profile data: the
    /// profile carries it, so a new derived-balance profile needs no
    /// new model branch here.
    fn balance_derived(&self) -> bool {
        self.profile.balance_derived
    }

    /// The Fireface UCX: same in-memory device, UCX topology and
    /// capabilities, so the FX panel, the Control Room and the UCX-only
    /// Settings rows can be used without the hardware.
    pub fn open_ucx() -> Result<Self, Error> {
        Self::open_with(&UCX_PROFILE)
    }

    /// The Fireface UC: the same in-memory device with the UC's topology and
    /// gated feature set (no EQ, dynamics or FX; the UC's Settings group).
    pub fn open_uc() -> Result<Self, Error> {
        Self::open_with(&UC_PROFILE)
    }

    /// The Babyface-classic simulation.
    pub fn open_babyface_classic() -> Result<Self, Error> {
        Self::open_with(&CLASSIC_PROFILE)
    }

    /// The Babyface Pro simulation (experimental profile).
    pub fn open_babyface_pro() -> Result<Self, Error> {
        Self::open_with(&BFPRO_PROFILE)
    }

    /// The Babyface Pro FX simulation (experimental profile).
    pub fn open_babyface_pro_fx() -> Result<Self, Error> {
        Self::open_with(&BFPROFX_PROFILE)
    }

    /// The Fireface UFX simulation (experimental profile).
    pub fn open_ufx() -> Result<Self, Error> {
        Self::open_with(&UFX_PROFILE)
    }

    /// The Fireface UFX II simulation (experimental profile).
    pub fn open_ufx_ii() -> Result<Self, Error> {
        Self::open_with(&UFXII_PROFILE)
    }

    /// The Fireface UFX III simulation (experimental profile).
    pub fn open_ufx_iii() -> Result<Self, Error> {
        Self::open_with(&UFXIII_PROFILE)
    }

    /// The Fireface UCX II simulation (experimental profile).
    pub fn open_ucx_ii() -> Result<Self, Error> {
        Self::open_with(&UCXII_PROFILE)
    }

    /// The Digiface USB simulation (experimental profile).
    pub fn open_digiface_usb() -> Result<Self, Error> {
        Self::open_with(&DIGIFACE_PROFILE)
    }

    /// The Fireface UFX+ simulation (experimental profile).
    pub fn open_ufx_plus() -> Result<Self, Error> {
        Self::open_with(&UFXPLUS_PROFILE)
    }

    /// The Fireface 802 simulation (experimental profile).
    pub fn open_fireface_802() -> Result<Self, Error> {
        Self::open_with(&FIREFFACE802_PROFILE)
    }

    /// The Fireface UC II simulation (experimental profile).
    pub fn open_uc_ii() -> Result<Self, Error> {
        Self::open_with(&UCII_PROFILE)
    }

    /// The MADIface Pro simulation (experimental profile).
    pub fn open_madiface_pro() -> Result<Self, Error> {
        Self::open_with(&MADIFACE_PRO_PROFILE)
    }

    /// The MADIface USB simulation (experimental profile).
    pub fn open_madiface_usb() -> Result<Self, Error> {
        Self::open_with(&MADIFACE_USB_PROFILE)
    }

    /// The Digiface AES simulation (experimental profile).
    pub fn open_digiface_aes() -> Result<Self, Error> {
        Self::open_with(&DIGIFACE_AES_PROFILE)
    }

    /// The Digiface Dante simulation (experimental profile).
    pub fn open_digiface_dante() -> Result<Self, Error> {
        Self::open_with(&DIGIFACE_DANTE_PROFILE)
    }

    /// The Digiface Ravenna simulation (experimental profile).
    pub fn open_digiface_ravenna() -> Result<Self, Error> {
        Self::open_with(&DIGIFACE_RAVENNA_PROFILE)
    }

    /// The Multiface III simulation (experimental profile).
    pub fn open_multiface_iii() -> Result<Self, Error> {
        Self::open_with(&MULTIFACE_III_PROFILE)
    }

    /// The Multiface Dante simulation (experimental profile).
    pub fn open_multiface_dante() -> Result<Self, Error> {
        Self::open_with(&MULTIFACE_DANTE_PROFILE)
    }

    /// Open the simulation for a canonical model name, resolved
    /// through the profile table ([`crate::profiles::by_model_name`]).
    /// `None` when no profile carries that name — callers decide
    /// their own unknown-model law instead of silently taking
    /// another model's topology (generic-audit B4).
    pub fn open_for_model(model: &str) -> Option<Result<Self, Error>> {
        crate::profiles::by_model_name(model).map(Self::open_with)
    }

    /// Open the simulation for one exact profile id.
    pub fn open_for_profile(id: crate::profile::ProfileId) -> Result<Self, Error> {
        Self::open_with(crate::profiles::profile(id))
    }

    /// Open the simulation for a profile slug, resolved through the
    /// profile table ([`crate::profiles::by_slug`]). `None` when no
    /// profile carries that slug.
    pub fn open_for_slug(slug: &str) -> Option<Result<Self, Error>> {
        crate::profiles::by_slug(slug).map(Self::open_with)
    }

    pub(crate) fn open_with(
        profile: &'static crate::profile::DeviceProfile,
    ) -> Result<Self, Error> {
        let model_name = profile.model_name;
        let capabilities = profile.capabilities();
        // Same topology as the real device, plus a mock-only demo
        // default: the first two (Mic) inputs start with phantom power
        // on, so the UI has something interesting to show immediately.
        let mut inputs = profile.build_inputs();
        // An instrument input whose preamp carries a pad or a level
        // switch is controlled by that switch, not by the generic
        // sensitivity switch. The preamp row is the law's input; no
        // model name is consulted.
        for (index, input) in inputs.iter_mut().enumerate() {
            let switched = profile
                .preamps
                .iter()
                .any(|p| p.input == index && (p.pad || p.level));
            if switched {
                input.sensitivity = None;
            }
        }
        // The simulation reports no version word; a version-gated
        // maximum resolves to its at-or-above branch.
        for preamp in profile.preamps_at(None) {
            let Some(ch) = inputs.get_mut(preamp.input) else {
                continue;
            };
            ch.has_pad = preamp.pad;
            ch.has_instrument = preamp.instrument;
            ch.has_autoset = preamp.autoset;
            ch.autoset = preamp.autoset;
            ch.phantom = preamp.phantom;
            let gain_max = preamp.gain_max_at(None);
            if gain_max > preamp.gain_min {
                let steps = ((gain_max - preamp.gain_min) / preamp.gain_step).round() as u32;
                ch.gain_max = Some(steps);
                ch.gain = Some(0);
            } else {
                ch.gain_max = None;
                ch.gain = None;
            }
            if preamp.level {
                ch.level = Some(InputLevel::Plus4dBu);
                ch.ref_level = 1;
            }
        }
        // Keep the first two mic inputs live in the demonstration.
        for ch in inputs.iter_mut().take(2) {
            if ch.channel_type == ChannelType::Mic {
                ch.phantom = true;
            }
        }

        // A unit with the DSP (the UCX) carries EQ/low cut and dynamics on
        // every hardware input and output, matching `Fireface::open`.  The
        // host builds its model from the descriptor defaults, so the fields a
        // served state does not carry (the hidden odd side of a linked pair)
        // hold these values, not the generic strip defaults.
        if capabilities.dynamics {
            for ch in inputs.iter_mut() {
                ch.eq = Some(InputEq::factory());
                ch.dynamics = Some(Dynamics::default());
            }
        }
        let mut outputs = profile.build_outputs();
        if capabilities.dynamics {
            for ch in outputs.iter_mut() {
                ch.eq = Some(InputEq::factory());
                ch.dynamics = Some(Dynamics::default());
            }
        }
        // The descriptor defaults of the host-owned strip leaves.  A served
        // state overrides every displayed channel; the hidden leaves keep
        // these values and become served when a pair splits.
        for (index, ch) in inputs.iter_mut().enumerate() {
            // The line reference is one group on the UC and one group for
            // inputs 5-8 on the UCX.  Reference leaves follow the group.
            ch.ref_level = if index >= 4 {
                0
            } else if !capabilities.input_level {
                0
            } else {
                1
            };
            ch.fx_send_db = -300.0;
        }
        let mut playbacks = profile.build_playbacks();
        for ch in playbacks.iter_mut() {
            ch.fx_send_db = -300.0;
        }
        for (index, ch) in outputs.iter_mut().enumerate() {
            // Phones uses its pair reference; the three line-output pairs
            // share the line-output reference.
            ch.ref_level = match index {
                0 | 1 => 1,
                2..=7 => 2,
                _ => 1,
            };
            // The strip leaf defaults to 1.0 on every output unless the
            // profile states that it carries the output reference code.
            ch.strip_level = if profile.output_strip_level_is_ref_code {
                ch.ref_level as f32
            } else {
                1.0
            };
        }

        let fx = capabilities.fx;
        Ok(Self {
            model_name: format!("{model_name} (mock)"),
            profile,
            capabilities,
            inputs,
            playbacks,
            outputs,
            settings: DeviceSettings {
                clock_source: "Internal".into(),
                // Matches the model's own Settings dialog: the Babyface
                // Pro FS reports its enum items, the Fireface models use
                // their fixed source list (the UCX has no LTC).
                clock_sources: profile
                    .clock_sources
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                dsp_software_version: 0,
                spdif_optical: false,
                spdif_emphasis: false,
                spdif_professional: false,
                spdif_enabled: false,
                pitch_percent: 0.0,
                ms_proc: false,
                an12: false,
                eq_for_record: false,
                optical_out_spdif: false,
                optical1_spdif: false,
                optical2_format: 0,
                dim: false,
                dim_amount_db: -20.0,
                dim_saved: Vec::new(),
                speaker_b: false,
                main_out: None,
                main_b_out: None,
                mono: false,
                output_mute_enable: true,
                mute_fx: false,
                external_input: false,
                external_input_channel: None,
                external_input_gain_db: 0.0,
                recall_db: -10.0,
                speaker_b_linked: false,
                cue_target: None,
                cue_target_pair: None,
                pfl_mode: false,
                pfl_exclusive: false,
                talkback_active: false,
                talk_channel: None,
                listen_channel: None,
                talkback_dim_db: -20.0,
                listenback_dim_db: -20.0,
                reset_balance_pan: false,
                link_rev: true,
                link_rev_main: false,
                phones_out: None,
                phones_2_out: None,
                phones_3_out: None,
                phones_4_out: None,
                fx_send_db: None,
                // A unit with an FX bus starts with both effects in the
                // block's default state, the way the real one does.
                reverb: fx.then(crate::channel::Reverb::default),
                echo: fx.then(crate::channel::Echo::default),
                width: 0.0,
                sample_rate: 48_000,
                line_in_ref: 0,
                line_in_ref_58: 0,
                line_out_ref: 2,
                phones_ref: 1,
                word_clock_single_speed: false,
                word_clock_termination: false,
                standalone_midi: false,
                input_source_adat2: false,
                word_clock_output: false,
                input_link: true,
                output_link: Vec::new(),
                input_pair_link: Vec::new(),
            },
            talkback_active: false,
            input_meters: vec![0.0; profile.input_count()],
            playback_meters: vec![0.0; profile.output_pair_count() * 2],
            tick: 0,
            // `TOTALCONTROL_MOCK_CC=1` (or any value) turns the mock into the
            // class-compliant personality's feature set, which is how the
            // gated UI is screenshotted without unplugging anything.
            // A model without the protocol-only feature set (the UC) keeps
            // answering that way; `TOTALCONTROL_MOCK_CC` only narrows the others.
            protocol_features: capabilities.protocol_features
                && std::env::var_os("TOTALCONTROL_MOCK_CC").is_none(),
            // `TOTALCONTROL_MOCK_DISCONNECT=1` (or any value) is how the
            // disconnected chip is screenshotted without unplugging
            // anything.
            connected: std::env::var_os("TOTALCONTROL_MOCK_DISCONNECT").is_none(),
            matrix_overrides: std::collections::HashMap::new(),
            split_source_faders: std::collections::HashMap::new(),
            main_coefficients: std::collections::HashMap::new(),
            soloed_at: std::collections::HashSet::new(),
            cell_mutes: std::collections::HashSet::new(),
            clock_pitch: 0.0,
            drained_gains: std::collections::HashMap::new(),
            drained_volumes: std::collections::HashMap::new(),
        })
    }
    /// Point this mock at the class-compliant personality's feature set, or
    /// back at the full one. See the field's own comment.
    pub fn set_protocol_features(&mut self, on: bool) {
        self.protocol_features = on;
    }

    /// Point this mock at "unplugged", or back. See the field's own
    /// comment.
    pub fn set_connected(&mut self, on: bool) {
        self.connected = on;
    }

    /// Queue a front-panel gain move as the real backend's drain would
    /// report it (the move also lands on the model, as an event does).
    pub fn simulate_drained_gain(&mut self, idx: usize, gain: u32) {
        self.drained_gains.insert(idx, gain);
        if let Some(input) = self.inputs.get_mut(idx) {
            input.gain = Some(gain);
        }
    }

    /// Queue a front-panel output-level move, as above.
    pub fn simulate_drained_volume(&mut self, idx: usize, volume: f32) {
        self.drained_volumes.insert(idx, volume);
        if let Some(output) = self.outputs.get_mut(idx) {
            output.volume = volume;
        }
    }

    /// The readable device-settings snapshot: settings and switches from
    /// the model, gains and volumes only where a front-panel move was
    /// simulated as drained. Mirrors the UC branch of the real backend.
    pub fn readable_state(&self) -> crate::fireface::device::ReadableState {
        let mut input_gain: Vec<(usize, u32)> =
            self.drained_gains.iter().map(|(&i, &g)| (i, g)).collect();
        input_gain.sort_unstable_by_key(|(i, _)| *i);
        let mut output_volume: Vec<(usize, f32)> =
            self.drained_volumes.iter().map(|(&i, &v)| (i, v)).collect();
        output_volume.sort_unstable_by_key(|(i, _)| *i);
        crate::fireface::device::ReadableState {
            // The dump flag names the readable format: a DSP unit's
            // full-dump format, versus the sparse format this snapshot
            // carries for a unit without the DSP surface.
            from_word_dump: self.profile.dsp,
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
            ..Default::default()
        }
    }

    fn update_meters(&mut self) {
        let mut rng = rand::thread_rng();
        self.tick += 1;

        for v in &mut self.input_meters {
            let target = rng.gen_range(0.0..0.95);
            *v += (target - *v) * 0.05;
            *v = v.clamp(0.0, 1.0);
        }
        for v in &mut self.playback_meters {
            let target = rng.gen_range(0.0..0.85);
            *v += (target - *v) * 0.03;
            *v = v.clamp(0.0, 1.0);
        }
    }

    pub fn input_meter(&self, idx: usize) -> f32 {
        self.input_meters.get(idx).copied().unwrap_or(0.0)
    }

    pub fn playback_meter(&self, idx: usize) -> f32 {
        self.playback_meters.get(idx).copied().unwrap_or(0.0)
    }

    pub fn input_meters(&self) -> &[f32] {
        &self.input_meters
    }

    pub fn playback_meters(&self) -> &[f32] {
        &self.playback_meters
    }

    fn channel(&self, ch: ChannelId) -> Result<(&bool, &bool), Error> {
        match ch {
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .map(|c| (&c.mute, &c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .map(|c| (&c.mute, &c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Playback {}", idx))),
            ChannelId::Output(idx) => self
                .outputs
                .get(idx)
                .map(|c| (&c.mute, &c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Output {}", idx))),
        }
    }

    fn channel_mut(&mut self, ch: ChannelId) -> Result<(&mut bool, &mut bool), Error> {
        match ch {
            ChannelId::Input(idx) => self
                .inputs
                .get_mut(idx)
                .map(|c| (&mut c.mute, &mut c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get_mut(idx)
                .map(|c| (&mut c.mute, &mut c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Playback {}", idx))),
            ChannelId::Output(idx) => self
                .outputs
                .get_mut(idx)
                .map(|c| (&mut c.mute, &mut c.solo))
                .ok_or_else(|| Error::InvalidChannel(format!("Output {}", idx))),
        }
    }

    /// Options-word flags, for the device sheet on the simulated models.
    pub fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        self.settings.spdif_professional = on;
        Ok(())
    }

    pub fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_single_speed = on;
        Ok(())
    }

    pub fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_termination = on;
        Ok(())
    }

    pub fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        self.settings.standalone_midi = on;
        Ok(())
    }

    pub fn set_input_source(&mut self, on: bool) -> Result<(), Error> {
        self.settings.input_source_adat2 = on;
        Ok(())
    }

    pub fn set_word_clock_output(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_output = on;
        Ok(())
    }

    pub fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        // M/S is stored per channel with no pair-state gate, split pair or
        // not.  A linked pair mirrors the value to the partner, as the
        // device setter does.
        if let Some(input) = self.inputs.get_mut(idx) {
            input.ms_proc = on;
        }
        if self.input_pair_linked(idx / 2) {
            if let Some(partner) = self.inputs.get_mut(idx ^ 1) {
                partner.ms_proc = on;
            }
        }
        Ok(())
    }

    pub fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if let Some(playback) = self.playbacks.get_mut(idx) {
            playback.ms_proc = on;
        }
        if self.playback_linked(idx / 2) {
            if let Some(partner) = self.playbacks.get_mut(idx ^ 1) {
                partner.ms_proc = on;
            }
        }
        Ok(())
    }

    pub fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if let Some(playback) = self.playbacks.get_mut(idx) {
            playback.phase = on;
        }
        Ok(())
    }

    /// The EQ slot of one input.  The mock profile decides whether the
    /// channel carries EQ; the index alone does not.
    fn input_eq_mut(&mut self, idx: usize) -> Result<&mut InputEq, Error> {
        self.inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?
            .eq
            .as_mut()
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx} has no EQ")))
    }
}

/// Mirror of the server's band-type code map for the mock machine.
fn mock_band_type(band: usize, code: u32) -> EqBandType {
    match (band, code.min(3)) {
        (0, 1) => EqBandType::LowShelf,
        (2, 1) => EqBandType::HighShelf,
        (2, 2) => EqBandType::LowPass,
        _ => EqBandType::Bell,
    }
}

impl RmeDevice for MockDevice {
    fn model_name(&self) -> &str {
        &self.model_name
    }

    fn profile_id(&self) -> Option<crate::profile::ProfileId> {
        Some(self.profile.id)
    }

    fn output_pair_count(&self) -> usize {
        self.profile.output_pair_count()
    }

    fn main_display_pairs(&self) -> usize {
        self.profile
            .main_display_pairs_at(self.settings.sample_rate)
    }

    fn meters(&self) -> Option<Vec<f32>> {
        Some(self.input_meters.clone())
    }

    fn playback_meters(&self) -> Option<Vec<f32>> {
        Some(self.playback_meters.clone())
    }

    fn protocol_features(&self) -> bool {
        self.protocol_features
    }

    fn capabilities(&self) -> crate::capabilities::DeviceCapabilities {
        let mut caps = self.capabilities;
        // The class-compliant switch overrides the model's own answer, so
        // `TOTALCONTROL_MOCK_CC` still hides the protocol-only controls.
        caps.protocol_features = self.protocol_features;
        caps.class_compliant = !self.protocol_features;
        // Only a class-compliant narrowing clears these: a profile that
        // has no protocol features by nature (the UC) keeps reporting
        // its own caps, like the real backend does.
        if !self.protocol_features && self.profile.capabilities().protocol_features {
            caps.eq = false;
            caps.low_cut = false;
            caps.loopback = false;
            caps.phase = false;
            caps.stereo_split = false;
        }
        caps
    }

    fn low_cut_supported(&self) -> bool {
        self.capabilities().low_cut
    }

    fn matrix_cells_supported(&self) -> bool {
        self.capabilities().matrix_cells
    }

    // The stored profile capabilities are the mock's answers, like
    // the hardware backend's profile.  Without these overrides the
    // trait defaults answer false, and a client that captures its
    // capability info from a mock profile (the TC client's served
    // info) loses phase, loopback, stereo split and output
    // balance even though the profile declares them.
    fn phase_supported(&self) -> bool {
        self.capabilities().phase
    }

    fn loopback_supported(&self) -> bool {
        self.capabilities().loopback
    }

    fn stereo_split_supported(&self) -> bool {
        self.capabilities().stereo_split
    }

    fn output_balance_supported(&self) -> bool {
        self.capabilities().output_balance
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn open() -> Result<Self, Error> {
        Self::open_ucx()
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

    fn output_display_order(&self) -> Vec<usize> {
        // Match the transport backend: the profile owns the display row and
        // the model keeps its output array in device order.
        self.profile.output_order().to_vec()
    }

    fn matrix_blocks_for_pair(&self, pair: usize) -> [usize; 2] {
        // The matrix block of a pair is its position in the profile's
        // output order (the DSP/display row), translated back when the
        // order is the identity. One law for every profile: the order
        // row supplies the mapping, the pair supplies the index.
        if let Some(dsp) = self
            .profile
            .output_order()
            .iter()
            .position(|&internal| internal == pair)
        {
            return [dsp * 2, dsp * 2 + 1];
        }
        [pair * 2, pair * 2 + 1]
    }

    fn factory_main_out_channel(&self) -> f32 {
        // The verified models factory-reset to display channel 6
        // (TMFX Total Reset, 2026-12-10).
        6.0
    }

    fn block5_tables(&self) -> &'static [crate::presets::Block5Table] {
        self.profile.block5
    }

    fn matrix_uses_display_order(&self) -> bool {
        // The matrix columns are already in display order exactly when
        // the profile's output order is the identity permutation: every
        // consumer's display translation is then the identity either
        // way, and a permuted order reports false.
        self.profile
            .output_order()
            .iter()
            .enumerate()
            .all(|(display, &internal)| display == internal)
    }

    fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let Some(input) = self.inputs.get_mut(idx) else {
            return Err(Error::InvalidChannel(format!("input {idx}")));
        };
        input.record = on;
        Ok(())
    }

    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        self.settings.line_in_ref = code;
        Ok(())
    }

    fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        if self.profile.line_in_ref_split {
            self.settings.line_in_ref_58 = code;
        } else {
            self.settings.line_in_ref = code;
        }
        Ok(())
    }

    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        self.settings.line_out_ref = code;
        Ok(())
    }

    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        self.settings.phones_ref = code;
        Ok(())
    }

    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        self.settings.spdif_professional = on;
        Ok(())
    }

    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_single_speed = on;
        Ok(())
    }

    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_termination = on;
        Ok(())
    }

    fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        self.settings.standalone_midi = on;
        Ok(())
    }

    fn set_input_source(&mut self, on: bool) -> Result<(), Error> {
        self.settings.input_source_adat2 = on;
        Ok(())
    }

    fn set_word_clock_output(&mut self, on: bool) -> Result<(), Error> {
        self.settings.word_clock_output = on;
        Ok(())
    }

    fn settings(&self) -> &DeviceSettings {
        &self.settings
    }

    fn settings_mut(&mut self) -> &mut DeviceSettings {
        &mut self.settings
    }

    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        if self.output_linked(pair) == linked {
            return Ok(());
        }
        let (left, right) = (pair * 2, pair * 2 + 1);
        if right >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output pair {pair}")));
        }
        // TotalMix keeps the even member of a split pair authoritative.  A
        // join makes the linked pair the even fader volume and balance; a
        // split reveals those same two values on both mono members.  The
        // balance leaf is neither derived from the two volumes nor
        // flattened into them.
        let even_volume = self.outputs[left].volume;
        let even_balance = self.outputs[left].balance;
        let derived = self.balance_derived();
        let pair_volume = if derived {
            even_volume.max(self.outputs[right].volume)
        } else {
            even_volume
        };
        let balance = if derived {
            crate::device::output_balance_from_volumes(
                even_volume,
                self.outputs[right].volume,
            )
        } else {
            even_balance
        };
        let saved = self.outputs.get(left).cloned();
        {
            let v = &mut self.settings.output_link;
            if v.len() <= pair {
                v.resize(pair + 1, true);
            }
            v[pair] = linked;
        }
        if linked {
            if let Some(saved) = saved {
                self.set_mute(ChannelId::Output(right), saved.mute)?;
                // The join mirror copies the written member's whole strip
                // (record, PFL, phase, M/S, width and the rest) to the
                // partner, as on inputs and playbacks.
                if let Some(right_ch) = self.outputs.get_mut(right) {
                    right_ch.record = saved.record;
                    right_ch.pfl = saved.pfl;
                    right_ch.phase_l = saved.phase_l;
                    right_ch.phase_r = saved.phase_r;
                    right_ch.ms_proc = saved.ms_proc;
                    right_ch.width = saved.width;
                    right_ch.gain_value = saved.gain_value;
                    right_ch.talkback_select = saved.talkback_select;
                    right_ch.no_trim = saved.no_trim;
                    right_ch.solo = saved.solo;
                    right_ch.strip_level = saved.strip_level;
                }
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
        if derived {
            if linked {
                // No balance register on these models; the derived
                // balance rebuilds both volumes from the pair level.
                let (gl, gr) =
                    crate::device::output_balance_to_volumes(pair_volume, balance);
                self.outputs[left].volume = gl;
                self.outputs[right].volume = gr;
                self.outputs[left].balance = balance;
                self.outputs[right].balance = balance;
            }
        } else {
            // UCX: both members carry the even fader volume and balance.
            for ch in [left, right] {
                self.outputs[ch].volume = pair_volume;
                self.outputs[ch].balance = balance;
            }
        }
        Ok(())
    }

    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        let (left, right) = (pair * 2, pair * 2 + 1);
        if !self.output_linked(pair) {
            return self.set_volume(
                ChannelId::Output(if which == 0 { left } else { right }),
                0,
                volume,
            );
        }
        if !self.balance_derived() {
            // Balance is a register separate from the two channel levels.
            self.set_volume(ChannelId::Output(left), 0, volume)?;
            return self.set_volume(ChannelId::Output(right), 0, volume);
        }
        // The UC derives balance from the two channel levels.
        let (new_left, new_right) = crate::device::linked_output_volumes(
            volume,
            self.outputs[left].volume,
            self.outputs[right].volume,
            self.outputs[left].balance,
        );
        self.set_volume(ChannelId::Output(left), 0, new_left)?;
        self.set_volume(ChannelId::Output(right), 0, new_right)
    }

    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error> {
        let vol = volume.clamp(0.0, 2.0);
        // A pair-level write replaces the custom mono cells for this source
        // and output pair, exactly as the UCX model does.
        let blocks = self.matrix_blocks_for_pair(output);
        self.matrix_overrides.retain(|&(cell_channel, block), _| {
            !(cell_channel == channel && blocks.contains(&block))
        });
        match channel {
            ChannelId::Input(idx) => {
                let ch = self
                    .inputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
                ch.volumes
                    .get_mut(output)
                    .map(|v| *v = vol)
                    .ok_or_else(|| Error::InvalidChannel(format!("Output {}", output)))?;
            }
            ChannelId::Playback(idx) => {
                let ch = self
                    .playbacks
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Playback {}", idx)))?;
                ch.volumes
                    .get_mut(output)
                    .map(|v| *v = vol)
                    .ok_or_else(|| Error::InvalidChannel(format!("Output {}", output)))?;
            }
            ChannelId::Output(idx) => {
                let ch = self
                    .outputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Output {}", idx)))?;
                ch.volume = vol;
                if self.balance_derived() && self.output_linked(idx / 2) {
                    let left = idx & !1;
                    let right = left | 1;
                    // Only a pair with both sides audible carries a
                    // balance.  A zero crossing must not overwrite the
                    // stored value with an extreme ratio.
                    if right < self.outputs.len()
                        && self.outputs[left].volume > 0.0
                        && self.outputs[right].volume > 0.0
                    {
                        let balance = crate::device::output_balance_from_volumes(
                            self.outputs[left].volume,
                            self.outputs[right].volume,
                        );
                        self.outputs[left].balance = balance;
                        self.outputs[right].balance = balance;
                    }
                }
            }
        }
        Ok(())
    }

    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> {
        match channel {
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .and_then(|c| c.volumes.get(output).copied())
                .ok_or_else(|| Error::InvalidChannel(format!("Channel {}", idx))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .and_then(|c| c.volumes.get(output).copied())
                .ok_or_else(|| Error::InvalidChannel(format!("Channel {}", idx))),
            ChannelId::Output(idx) => self
                .outputs
                .get(idx)
                .map(|c| c.volume)
                .ok_or_else(|| Error::InvalidChannel(format!("Output {}", idx))),
        }
    }

    fn matrix_cell(&self, channel: ChannelId, block: usize) -> Option<f32> {
        if let Some(gain) = self.matrix_overrides.get(&(channel, block)) {
            // A zero-gain override is a removed routing, not a cell at 0 dB.
            return (*gain > 0.0).then_some(*gain);
        }
        // The matrix block is in DSP order; the output array is in
        // device order. The profile's output order is the one mapping
        // (identity for most profiles), inverse to
        // `matrix_blocks_for_pair`.
        let pair = self
            .profile
            .output_order()
            .get(block / 2)
            .copied()
            .unwrap_or(block / 2);
        let side = block % 2;
        // An unlinked source is mono and its pan into a stereo destination
        // uses the equal-power law; a linked source pair feeds the split
        // mono blocks with its pair level.
        let equal_power = |volume: f32, pan: i8| {
            let v = volume.clamp(0.0, 2.0);
            let theta = (pan.clamp(-100, 100) as f32 / 100.0 + 1.0) * std::f32::consts::FRAC_PI_4;
            (v * theta.cos(), v * theta.sin())
        };
        let balance = |volume: f32, pan: i8| {
            let v = volume.clamp(0.0, 2.0);
            let p = pan.clamp(-100, 100) as f32 / 100.0;
            let left = v * if p > 0.0 { 1.0 - p } else { 1.0 };
            let right = v * if p < 0.0 { 1.0 + p } else { 1.0 };
            (left, right)
        };
        let pan_law = |volume: f32, pan: i8| {
            if self.profile.equal_power_pan_only {
                // No balance pan table on this profile: the cell
                // carries the equal-power pan.
                equal_power(volume, pan)
            } else if self.output_linked(pair) {
                balance(volume, pan)
            } else {
                equal_power(volume, pan)
            }
        };
        match channel {
            ChannelId::Input(idx) => {
                let ch = self.inputs.get(idx)?;
                let volume = *ch.volumes.get(pair)?;
                if self.input_pair_linked(idx / 2) {
                    if self.output_linked(pair) {
                        (side == idx % 2 && volume > 0.0).then_some(volume)
                    } else {
                        (volume > 0.0).then_some(volume)
                    }
                } else {
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_law(volume, pan);
                    let gain = if side == 0 { left } else { right };
                    (gain > 0.0).then_some(gain)
                }
            }
            ChannelId::Playback(idx) => {
                let ch = self.playbacks.get(idx)?;
                let volume = *ch.volumes.get(pair)?;
                if self.playback_linked(idx / 2) {
                    if self.output_linked(pair) {
                        (side == idx % 2 && volume > 0.0).then_some(volume)
                    } else {
                        (volume > 0.0).then_some(volume)
                    }
                } else {
                    let pan = ch.pans.get(pair).copied().unwrap_or(0);
                    let (left, right) = pan_law(volume, pan);
                    let gain = if side == 0 { left } else { right };
                    (gain > 0.0).then_some(gain)
                }
            }
            ChannelId::Output(_) => None,
        }
    }

    fn has_pair_cell_override(&self, channel: ChannelId, pair: usize) -> bool {
        self.matrix_blocks_for_pair(pair)
            .iter()
            .any(|block| self.matrix_overrides.contains_key(&(channel, *block)))
    }

    fn set_matrix_cell(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if block >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        self.matrix_overrides
            .insert((channel, block), gain.clamp(0.0, 2.0));
        Ok(())
    }

    fn set_split_source_fader(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if block >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        self.split_source_faders
            .insert((channel, block), gain.clamp(0.0, 2.0));
        Ok(())
    }

    fn set_matrix_coefficient(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        if block >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        self.main_coefficients
            .insert((channel, block), gain.clamp(0.0, 2.0));
        Ok(())
    }

    fn clear_all_routings(&mut self) {
        // The host matrix clear writes level -300, pan 0 and flags 0 for
        // every input and playback source.  The model stores the level in
        // `volumes`, the pan in `pans`/`balance` and the flag in the solo
        // scope, so all three are cleared here as one transition.
        for input in &mut self.inputs {
            input.volumes.iter_mut().for_each(|volume| *volume = 0.0);
            input.pans.iter_mut().for_each(|pan| *pan = 0);
            input.balance.iter_mut().for_each(|balance| *balance = 0);
        }
        for playback in &mut self.playbacks {
            playback.volumes.iter_mut().for_each(|volume| *volume = 0.0);
            playback.pans.iter_mut().for_each(|pan| *pan = 0);
            playback.balance.iter_mut().for_each(|balance| *balance = 0);
        }
        self.matrix_overrides.clear();
        self.cell_mutes.clear();
    }

    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        let pan = pan.clamp(-100, 100);
        match channel {
            ChannelId::Input(idx) => {
                let ch = self
                    .inputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
                if output >= ch.pans.len() {
                    return Err(Error::InvalidChannel(format!("Output {}", output)));
                }
                ch.pans[output] = pan;
            }
            ChannelId::Playback(idx) => {
                let ch = self
                    .playbacks
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Playback {}", idx)))?;
                if output >= ch.pans.len() {
                    return Err(Error::InvalidChannel(format!("Output {}", output)));
                }
                ch.pans[output] = pan;
            }
            ChannelId::Output(idx) => {
                if idx >= self.outputs.len() {
                    return Err(Error::InvalidChannel(format!("Output {}", idx)));
                }
                let pair = idx / 2;
                let (left, right) = (pair * 2, pair * 2 + 1);
                if self.balance_derived() {
                    // No balance register on these models: a linked pair
                    // carries the balance as the difference between its
                    // two volumes.
                    if !self.output_linked(pair) {
                        return Ok(());
                    }
                    let current = self.outputs[left].volume.max(self.outputs[right].volume);
                    let (gl, gr) =
                        crate::device::output_balance_to_volumes(current, pan);
                    self.outputs[left].volume = gl;
                    self.outputs[right].volume = gr;
                    self.outputs[left].balance = pan;
                    self.outputs[right].balance = pan;
                } else if self.output_linked(pair) {
                    // A linked UCX pair writes both members; a split pair
                    // writes only the addressed mono channel.
                    self.outputs[left].balance = pan;
                    self.outputs[right].balance = pan;
                } else {
                    self.outputs[idx].balance = pan;
                }
            }
        }
        Ok(())
    }

    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> {
        match channel {
            ChannelId::Input(idx) => self
                .inputs
                .get(idx)
                .and_then(|c| c.pans.get(output).copied())
                .ok_or_else(|| Error::InvalidChannel(format!("Channel {}", idx))),
            ChannelId::Playback(idx) => self
                .playbacks
                .get(idx)
                .and_then(|c| c.pans.get(output).copied())
                .ok_or_else(|| Error::InvalidChannel(format!("Channel {}", idx))),
            ChannelId::Output(idx) => {
                if !self.output_linked(idx / 2) {
                    return Ok(0);
                }
                if self.balance_derived() {
                    let left = idx & !1;
                    let right = left + 1;
                    Ok(crate::device::output_balance_from_volumes(
                        self.outputs[left].volume,
                        self.outputs[right].volume,
                    ))
                } else {
                    Ok(self.outputs.get(idx).map(|o| o.balance).unwrap_or(0))
                }
            }
        }
    }

    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        let ch = self.channel_mut(channel)?;
        *ch.0 = mute;
        Ok(())
    }

    fn mute(&self, channel: ChannelId) -> Result<bool, Error> {
        let ch = self.channel(channel)?;
        Ok(*ch.0)
    }

    fn factory_channel_name(&self, channel: ChannelId) -> Option<String> {
        self.profile.factory_channel_name(channel)
    }

    fn reset_names(&mut self) -> Result<(), Error> {
        let channels = self.profile.channels;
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

    fn set_pfl_mode(&mut self, pfl: bool, exclusive: bool) -> Result<(), Error> {
        self.settings.pfl_mode = pfl;
        self.settings.pfl_exclusive = exclusive;
        Ok(())
    }

    fn set_pfl(&mut self, channel: ChannelId, on: bool) -> Result<(), Error> {
        match channel {
            ChannelId::Input(idx) => {
                let input = self
                    .inputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
                input.pfl = on;
            }
            ChannelId::Playback(idx) => {
                let playback = self
                    .playbacks
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Playback {idx}")))?;
                playback.pfl = on;
            }
            ChannelId::Output(_) => {}
        }
        Ok(())
    }

    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        if solo {
            self.soloed_at.insert((channel, usize::MAX));
        } else {
            self.soloed_at.remove(&(channel, usize::MAX));
        }
        let any = self.soloed_at.iter().any(|(scoped, _)| *scoped == channel);
        let ch = self.channel_mut(channel)?;
        *ch.1 = any;
        Ok(())
    }

    fn solo(&self, channel: ChannelId) -> Result<bool, Error> {
        let ch = self.channel(channel)?;
        Ok(*ch.1)
    }

    fn solo_at(&self, channel: ChannelId, pair: usize) -> Result<bool, Error> {
        Ok(self.soloed_at.contains(&(channel, usize::MAX))
            || self.soloed_at.contains(&(channel, pair)))
    }

    fn set_solo_at(&mut self, channel: ChannelId, pair: usize, solo: bool) -> Result<(), Error> {
        if solo {
            self.soloed_at.insert((channel, pair));
        } else {
            self.soloed_at.remove(&(channel, pair));
        }
        let any = self.soloed_at.iter().any(|(scoped, _)| *scoped == channel);
        match channel {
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
            ChannelId::Output(idx) => {
                if let Some(channel) = self.outputs.get_mut(idx) {
                    channel.solo = any;
                }
            }
        }
        Ok(())
    }

    fn set_cell_mute(
        &mut self,
        channel: ChannelId,
        block: usize,
        mute: bool,
    ) -> Result<(), Error> {
        if block >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("output block {block}")));
        }
        if matches!(channel, ChannelId::Output(_)) {
            return Err(Error::InvalidChannel("output is not a matrix source".into()));
        }
        if mute {
            self.cell_mutes.insert((channel, block));
        } else {
            self.cell_mutes.remove(&(channel, block));
        }
        Ok(())
    }

    fn cell_muted(&self, channel: ChannelId, block: usize) -> Result<bool, Error> {
        Ok(self.cell_mutes.contains(&(channel, block)))
    }

    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
        if inp.channel_type != ChannelType::Mic {
            return Err(Error::InvalidChannel(format!(
                "Input {} has no 48V phantom power",
                idx
            )));
        }
        inp.phantom = on;
        Ok(())
    }

    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
        // Mic inputs carry the model pad field; the UC instrument
        // inputs 3/4 have a real pad switch per their profile.
        if inp.channel_type != ChannelType::Mic && !inp.has_pad {
            return Err(Error::InvalidChannel(format!(
                "Input {} has no pad switch",
                idx
            )));
        }
        inp.pad = on;
        Ok(())
    }

    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
        if inp.gain_max.is_none() {
            return Err(Error::InvalidChannel(format!(
                "Input {} has no gain control",
                idx
            )));
        }
        let clamped = inp.gain_max.map_or(gain, |max| gain.min(max));
        inp.gain = Some(clamped);
        Ok(())
    }

    /// Trim exists on hardware inputs and software playbacks; the mock
    /// stores the value so `--mock` behaves like a real backend, with no
    /// hardware write.
    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        let db = db.clamp(-65.0, 0.0);
        match channel {
            ChannelId::Input(idx) => {
                let inp = self
                    .inputs
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
                inp.trim = db;
            }
            ChannelId::Playback(idx) => {
                let pb = self
                    .playbacks
                    .get_mut(idx)
                    .ok_or_else(|| Error::InvalidChannel(format!("Playback {}", idx)))?;
                pb.trim = db;
            }
            ChannelId::Output(_) => {
                return Err(Error::InvalidChannel(
                    "Trim applies to inputs and playbacks".into(),
                ))
            }
        }
        Ok(())
    }

    fn set_sensitivity(&mut self, idx: usize, sensitivity: Sensitivity) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {}", idx)))?;
        if inp.channel_type != ChannelType::Instrument {
            return Err(Error::InvalidChannel(format!(
                "Input {} has no sensitivity switch",
                idx
            )));
        }
        inp.sensitivity = Some(sensitivity);
        Ok(())
    }

    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.settings.pitch_percent = pitch_percent.clamp(-5.0, 5.0);
        self.clock_pitch = self.settings.pitch_percent;
        Ok(())
    }

    fn write_pitch_clock(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.clock_pitch = pitch_percent.clamp(-5.0, 5.0);
        Ok(())
    }

    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        self.settings.sample_rate = rate;
        Ok(())
    }

    fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        self.settings.sample_rate = rate;
        Ok(rate)
    }

    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        let o = self
            .outputs
            .get_mut(out)
            .ok_or_else(|| Error::InvalidChannel(format!("Output {out}")))?;
        o.loopback = on;
        Ok(())
    }

    fn set_an12(&mut self, on: bool) -> Result<(), Error> {
        self.settings.an12 = on;
        Ok(())
    }

    fn set_ms_proc(&mut self, on: bool) -> Result<(), Error> {
        self.settings.ms_proc = on;
        Ok(())
    }

    fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <MockDevice>::set_input_ms_proc(self, idx, on)
    }

    fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <MockDevice>::set_playback_ms_proc(self, idx, on)
    }

    fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        <MockDevice>::set_playback_phase(self, idx, on)
    }

    fn set_dim(&mut self, on: bool) -> Result<(), Error> {
        self.settings.dim = on;
        Ok(())
    }

    fn set_dim_with(&mut self, on: bool, amount_db: f32) -> Result<(), Error> {
        self.settings.dim_amount_db = amount_db.clamp(-65.0, 0.0);
        self.set_dim(on)
    }

    fn set_main_recall(&mut self, db: f32) -> Result<(), Error> {
        let pair = self
            .settings
            .main_out
            .ok_or_else(|| Error::InvalidChannel("Recall needs a Main Out".into()))?;
        let db = db.clamp(-65.0, 6.0);
        self.settings.recall_db = db;
        let level = 10f32.powf(db / 20.0);
        self.set_volume(ChannelId::Output(pair * 2), 0, level)?;
        self.set_volume(ChannelId::Output(pair * 2 + 1), 0, level)
    }

    fn set_main_out(&mut self, pair: Option<usize>) -> Result<(), Error> {
        if let Some(pair) = pair {
            if pair >= self.output_pair_count() {
                return Err(Error::InvalidChannel(format!("output pair {pair}")));
            }
            self.set_output_linked(pair, true)?;
        }
        if self.settings.main_out != pair {
            self.settings.speaker_b = false;
            self.settings.main_out = pair;
        }
        Ok(())
    }

    fn set_main_out_b(&mut self, pair: Option<usize>) -> Result<(), Error> {
        if let Some(pair) = pair {
            if pair >= self.output_pair_count() {
                return Err(Error::InvalidChannel(format!("output pair {pair}")));
            }
            self.set_output_linked(pair, true)?;
        }
        if self.settings.main_b_out != pair {
            self.settings.speaker_b = false;
            self.settings.main_b_out = pair;
        }
        Ok(())
    }

    fn set_mute_fx(&mut self, on: bool) -> Result<(), Error> {
        self.settings.mute_fx = on;
        Ok(())
    }

    fn set_external_input(
        &mut self,
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    ) -> Result<(), Error> {
        self.settings.external_input = on;
        self.settings.external_input_channel = source;
        self.settings.external_input_gain_db = gain_db;
        Ok(())
    }

    fn set_speaker_b(&mut self, on: bool) -> Result<(), Error> {
        // Turning Speaker B on needs both assignments; turning it off
        // only clears the flag, as on the Fireface backend.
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
        self.settings.speaker_b = on;
        Ok(())
    }

    fn set_mono(&mut self, on: bool) -> Result<(), Error> {
        self.settings.mono = on;
        Ok(())
    }

    fn set_cue_target(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.settings.cue_target_pair = pair;
        Ok(())
    }

    fn set_speaker_b_linked(&mut self, on: bool) -> Result<(), Error> {
        self.settings.speaker_b_linked = on;
        Ok(())
    }

    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        self.settings.eq_for_record = on;
        Ok(())
    }

    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.settings.optical_out_spdif = spdif;
        Ok(())
    }

    fn set_optical1_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.settings.optical1_spdif = spdif;
        Ok(())
    }

    fn set_optical2_format(&mut self, format: u16) -> Result<(), Error> {
        self.settings.optical2_format = format;
        self.settings.optical_out_spdif = format == 1;
        Ok(())
    }

    fn set_cue(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        if channel >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("Output {channel}")));
        }
        for out in self.outputs.iter_mut() {
            out.cue = false;
        }
        // Cueing the target pair itself engages nothing, as on the
        // Fireface devices: the previous cue is released above and
        // CueChannel serves -1.
        if on && self.settings.cue_target_pair == Some(channel / 2) {
            return Ok(());
        }
        if on {
            if self.output_linked(channel / 2) {
                // A linked pair is one output and cues both DSP sides.
                for side in 0..2 {
                    if let Some(output) = self.outputs.get_mut(channel / 2 * 2 + side) {
                        output.cue = true;
                    }
                }
            } else if let Some(output) = self.outputs.get_mut(channel) {
                output.cue = true;
            }
        }
        Ok(())
    }

    fn cue(&self) -> Option<usize> {
        self.outputs.iter().position(|output| output.cue)
    }

    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        self.settings.input_link = linked;
        Ok(())
    }

    fn apply_binding(
        &mut self,
        binding: &totalcontrol_protocol::FieldBinding,
        channel: ChannelId,
        _dest: Option<u8>,
        scalar: totalcontrol_protocol::Scalar,
    ) -> Result<(), Error> {
        use totalcontrol_protocol::{FieldId, Scalar};
        let ChannelId::Input(input) = channel else {
            return Err(Error::InvalidChannel(format!(
                "mock binding requires an input channel, got {channel:?}"
            )));
        };
        match (binding.field, scalar) {
            (FieldId::Phase, Scalar::Bool(on)) => self.set_phase(input, on),
            (FieldId::AutoSet, Scalar::Bool(on)) => self.set_autoset(input, on),
            (FieldId::Record, Scalar::Bool(on)) => self.set_input_record(input, on),
            (FieldId::Phantom, Scalar::Bool(on)) => self.set_input_phantom(input, on),
            (FieldId::Instrument, Scalar::Bool(on)) => {
                self.set_input_instrument(input, on)
            }
            (FieldId::ReferenceLevel, Scalar::Index(raw)) => {
                self.set_ref_level(input, raw.min(u16::MAX as u32) as u16)
            }
            (FieldId::PreampGain, Scalar::Index(gain)) => self.set_input_gain(input, gain),
            (FieldId::FxSend, Scalar::Number(db)) => {
                self.set_channel_fx_send(ChannelId::Input(input), db)
            }
            (FieldId::EqEnabled, Scalar::Bool(on)) => self.set_eq_enabled(input, on),
            (FieldId::LowCutEnabled, Scalar::Bool(on)) => {
                self.set_eq_low_cut_enabled(input, on)
            }
            (FieldId::LowCutFreq, Scalar::Number(hz)) => {
                self.set_eq_low_cut_freq(input, hz.round().clamp(20.0, 500.0) as u16)
            }
            (FieldId::LowCutSlope, Scalar::Index(slope)) => {
                self.set_eq_low_cut_slope(input, slope.min(255) as u8)
            }
            (FieldId::EqBand1Freq, Scalar::Number(hz)) => {
                self.set_eq_band_freq(input, 0, hz.round().clamp(20.0, 20_000.0) as u16)
            }
            (FieldId::EqBand2Freq, Scalar::Number(hz)) => {
                self.set_eq_band_freq(input, 1, hz.round().clamp(20.0, 20_000.0) as u16)
            }
            (FieldId::EqBand3Freq, Scalar::Number(hz)) => {
                self.set_eq_band_freq(input, 2, hz.round().clamp(20.0, 20_000.0) as u16)
            }
            (FieldId::EqBand1Q, Scalar::Number(q)) => self.set_eq_band_q(input, 0, q),
            (FieldId::EqBand2Q, Scalar::Number(q)) => self.set_eq_band_q(input, 1, q),
            (FieldId::EqBand3Q, Scalar::Number(q)) => self.set_eq_band_q(input, 2, q),
            (FieldId::EqBand1Gain, Scalar::Number(db)) => {
                self.set_eq_band_gain(input, 0, db)
            }
            (FieldId::EqBand2Gain, Scalar::Number(db)) => {
                self.set_eq_band_gain(input, 1, db)
            }
            (FieldId::EqBand3Gain, Scalar::Number(db)) => {
                self.set_eq_band_gain(input, 2, db)
            }
            (FieldId::EqBand1Type, Scalar::Index(code)) => {
                self.set_eq_band_type(input, 0, mock_band_type(0, code))
            }
            (FieldId::EqBand3Type, Scalar::Index(code)) => {
                self.set_eq_band_type(input, 2, mock_band_type(2, code))
            }
            (FieldId::DynamicsEnabled, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.on = v >= 0.5)
            }
            (FieldId::AutoLevelEnabled, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.auto_level = v >= 0.5)
            }
            (FieldId::AutoMaxGain, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.auto_max_gain_db = v.clamp(0.0, 18.0))
            }
            (FieldId::AutoHeadroom, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.auto_headroom_db = v.clamp(3.0, 12.0))
            }
            (FieldId::AutoRise, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.auto_rise_s = v.clamp(0.1, 9.9))
            }
            (FieldId::CompGain, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.gain_db = v.clamp(-30.0, 30.0))
            }
            (FieldId::CompAttack, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| {
                    d.attack_ms = v.round().clamp(0.0, 200.0) as u16
                })
            }
            (FieldId::CompRelease, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| {
                    d.release_ms = v.round().clamp(100.0, 999.0) as u16
                })
            }
            (FieldId::CompThreshold, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.comp_threshold_db = v.clamp(-60.0, 0.0))
            }
            (FieldId::CompRatio, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.comp_ratio = v.clamp(1.0, 10.0))
            }
            (FieldId::ExpThreshold, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.exp_threshold_db = v.clamp(-99.0, -20.0))
            }
            (FieldId::ExpRatio, Scalar::Number(v)) => {
                self.mock_dynamics_field(input, |d| d.exp_ratio = v.clamp(1.0, 10.0))
            }
            (FieldId::Pad, Scalar::Bool(on)) => self.set_input_pad(input, on),
            (FieldId::ReferenceLevel, Scalar::Index(raw)) => {
                // UCX arm above matches first for UCX bindings; the UC
                // reference binding reaches here only via its own row.
                self.set_ref_level(input, raw.min(u16::MAX as u32) as u16)
            }
            (other, _) => Err(Error::InvalidChannel(format!(
                "no mock machine update for field {other:?}"
            ))),
        }
    }

    fn set_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        inp.phase = invert;
        if idx % 2 == 1 {
            self.inputs[idx - 1].phase_r = invert;
        }
        Ok(())
    }

    fn set_input_phase_right(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        inp.phase_r = invert;
        if idx % 2 == 0 && idx + 1 < self.inputs.len() {
            self.inputs[idx + 1].phase = invert;
        }
        Ok(())
    }

    fn set_input_gain_right(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        inp.gain_right = Some(gain.min(inp.gain_max.unwrap_or(gain)));
        Ok(())
    }

    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        if !inp.has_instrument {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no instrument switch"
            )));
        }
        inp.instrument = on;
        Ok(())
    }

    fn set_autoset(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        if !inp.has_autoset {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no AutoSet"
            )));
        }
        inp.autoset = on;
        Ok(())
    }

    fn input_level_options(&self, idx: usize) -> Vec<(&'static str, u16)> {
        // The mock carries the same Level Range law as the served
        // profiles: template on UCX inputs 3/4, +13/+19 dBu on
        // UCX II inputs 3-8, nothing elsewhere.
        use crate::profile::ProfileId;
        match self.profile.id {
            ProfileId::BabyfacePro if (2..4).contains(&idx) => {
                crate::babyface_classic::PRO_REF_OPTIONS.to_vec()
            }
            ProfileId::UcxIf0 | ProfileId::UcxIf5 if (2..4).contains(&idx) => InputLevel::ALL
                .iter()
                .map(|level| (level.label(), level.code()))
                .collect(),
            ProfileId::UcxIi if (2..8).contains(&idx) => {
                crate::fireface::packed::packed_input_level_range(0x25, idx).to_vec()
            }
            _ => Vec::new(),
        }
    }

    fn sample_rates(&self) -> &'static [u32] {
        if self.profile.id == crate::profile::ProfileId::DigifaceAvb {
            &[44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
        } else {
            &crate::pw_clock::DEVICE_SAMPLE_RATES
        }
    }

    fn set_input_level(&mut self, idx: usize, level: InputLevel) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        inp.level = Some(level);
        Ok(())
    }

    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        let out = self
            .outputs
            .get_mut(output)
            .ok_or_else(|| Error::InvalidChannel(format!("Output {output}")))?;
        out.talkback = on;
        Ok(())
    }

    fn talkback_active(&self) -> Option<bool> {
        Some(self.talkback_active)
    }

    fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        self.talkback_active = on;
        self.settings.talkback_active = on;
        Ok(())
    }

    fn set_output_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        let out = self
            .outputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Output {idx}")))?;
        if idx % 2 == 0 {
            out.phase_l = invert;
        } else {
            out.phase_r = invert;
        }
        Ok(())
    }

    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if idx >= self.outputs.len() {
            return Err(Error::InvalidChannel(format!("Output {idx}")));
        }
        self.outputs[idx].no_trim = on;
        if self.output_linked(idx / 2) {
            self.outputs[idx ^ 1].no_trim = on;
        }
        Ok(())
    }

    fn set_fx_send(&mut self, db: f32) -> Result<(), Error> {
        self.settings.fx_send_db = Some(db.clamp(-65.0, 0.0));
        Ok(())
    }

    fn set_fx_return(&mut self, output: usize, db: f32) -> Result<(), Error> {
        if let Some(ch) = self.outputs.get_mut(output) {
            ch.fx_return_db = db.clamp(-65.0, 6.0);
        }
        Ok(())
    }

    fn set_channel_fx_send(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        let stored = if db <= -300.0 {
            -300.0
        } else {
            db.clamp(-65.0, 0.0)
        };
        match channel {
            ChannelId::Input(idx) => {
                if let Some(ch) = self.inputs.get_mut(idx) {
                    ch.fx_send_db = stored;
                }
            }
            ChannelId::Playback(idx) => {
                if let Some(ch) = self.playbacks.get_mut(idx) {
                    ch.fx_send_db = stored;
                }
            }
            ChannelId::Output(_) => {}
        }
        Ok(())
    }

    fn set_stereo_split(&mut self, pb: usize, split: bool) -> Result<(), Error> {
        if pb >= self.playbacks.len() {
            return Err(Error::InvalidChannel(format!("Playback {pb}")));
        }
        self.playbacks[pb].split = split;
        self.playbacks[pb ^ 1].split = split;
        Ok(())
    }

    fn set_width(&mut self, width: f32) -> Result<(), Error> {
        self.settings.width = width.clamp(-1.0, 1.0);
        Ok(())
    }

    fn set_channel_width(&mut self, channel: ChannelId, width: f32) -> Result<(), Error> {
        let width = width.clamp(-1.0, 1.0);
        match channel {
            ChannelId::Input(idx) => {
                let base = idx & !1;
                if base + 1 >= self.inputs.len() {
                    return Err(Error::InvalidChannel(format!("Input {idx}")));
                }
                self.inputs[idx].width = width;
                if self.input_pair_linked(base / 2) {
                    self.inputs[idx ^ 1].width = width;
                }
            }
            ChannelId::Playback(idx) => {
                let base = idx & !1;
                if base + 1 >= self.playbacks.len() {
                    return Err(Error::InvalidChannel(format!("Playback {idx}")));
                }
                self.playbacks[idx].width = width;
                if self.playback_linked(base / 2) {
                    self.playbacks[idx ^ 1].width = width;
                }
            }
            ChannelId::Output(_) => {
                return Err(Error::InvalidChannel("Output has no width".into()))
            }
        }
        Ok(())
    }

    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        let every_input = self.profile.ref_level_without_input_level;
        let has_options = !self.input_level_options(idx).is_empty();
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        // A profile may carry a reference-level switch on every input;
        // otherwise only inputs with the level selector this models
        // accept the write.
        if inp.level.is_none() && !every_input && !has_options {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no ref-level switch"
            )));
        }
        inp.ref_level = raw;
        if inp.level.is_some() {
            inp.level = InputLevel::from_code(raw);
        }
        Ok(())
    }

    // ── Hardware DSP EQ ─────────────────────────────────────────────

    fn set_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        let slot = match channel {
            ChannelId::Input(i) => self.inputs.get_mut(i).and_then(|c| c.dynamics.as_mut()),
            ChannelId::Output(i) => self.outputs.get_mut(i).and_then(|c| c.dynamics.as_mut()),
            ChannelId::Playback(_) => None,
        };
        match slot {
            Some(d) => {
                *d = *dynamics;
                Ok(())
            }
            None => Err(Error::InvalidChannel(format!(
                "{channel:?} has no dynamics"
            ))),
        }
    }

    fn set_eq_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        let inp = self
            .inputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        match inp.eq.as_mut() {
            Some(eq) => {
                eq.enabled = on;
                Ok(())
            }
            None => Err(Error::InvalidChannel(format!("Input {idx} has no EQ"))),
        }
    }

    fn set_eq_band_type(
        &mut self,
        idx: usize,
        band: usize,
        band_type: EqBandType,
    ) -> Result<(), Error> {
        if band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ band {band}")));
        }
        if !EqBandType::for_band(band).contains(&band_type) {
            return Err(Error::InvalidChannel(format!(
                "EQ band {} has no {band_type} type",
                band + 1
            )));
        }
        let eq = self.input_eq_mut(idx)?;
        eq.bands[band].band_type = band_type;
        Ok(())
    }

    fn set_output_eq(
        &mut self,
        idx: usize,
        eq: &InputEq,
    ) -> Result<(), Error> {
        // The simulation carries output EQ like the Fireface it
        // stands in for: the whole block lands in the model, so a
        // read-modify-write reads back what it just wrote.
        let out = self
            .outputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        if out.eq.is_none() {
            return Err(Error::InvalidChannel(format!("output {idx} has no EQ")));
        }
        out.eq = Some(*eq);
        Ok(())
    }

    fn set_room_eq(&mut self, idx: usize, room: &RoomEq) -> Result<(), Error> {
        let out = self
            .outputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        out.roomeq = Some(*room);
        Ok(())
    }

    fn set_output_delay_ms(&mut self, idx: usize, ms: f32) -> Result<(), Error> {
        let out = self
            .outputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        out.delay_ms = ms.max(0.0);
        Ok(())
    }

    fn set_output_gain_value(&mut self, idx: usize, v: f32) -> Result<(), Error> {
        let out = self
            .outputs
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("output {idx}")))?;
        out.gain_value = v;
        Ok(())
    }

    fn set_eq_band_freq(&mut self, idx: usize, band: usize, freq_hz: u16) -> Result<(), Error> {
        if band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ band {band}")));
        }
        let clamped = freq_hz.min(20_000);
        self.input_eq_mut(idx)?.bands[band].freq_hz = clamped;
        Ok(())
    }

    fn set_eq_band_q(&mut self, idx: usize, band: usize, q: f32) -> Result<(), Error> {
        if band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ band {band}")));
        }
        let clamped = q.clamp(0.05, 10.0);
        self.input_eq_mut(idx)?.bands[band].q = clamped;
        Ok(())
    }

    fn set_eq_band_gain(&mut self, idx: usize, band: usize, gain_db: f32) -> Result<(), Error> {
        if band >= 3 {
            return Err(Error::InvalidChannel(format!("EQ band {band}")));
        }
        let clamped = gain_db.clamp(-24.0, 24.0);
        self.input_eq_mut(idx)?.bands[band].gain_db = clamped;
        Ok(())
    }

    fn set_eq_low_cut_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.input_eq_mut(idx)?.low_cut_enabled = on;
        Ok(())
    }

    fn set_eq_low_cut_freq(&mut self, idx: usize, freq_hz: u16) -> Result<(), Error> {
        let clamped = freq_hz.min(20_000);
        self.input_eq_mut(idx)?.low_cut_freq_hz = clamped;
        Ok(())
    }

    fn set_eq_low_cut_slope(&mut self, idx: usize, slope_db_oct: u8) -> Result<(), Error> {
        self.input_eq_mut(idx)?.low_cut_slope_db_oct = slope_db_oct;
        Ok(())
    }

    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        if !self.settings.clock_sources.iter().any(|s| s == source) {
            return Err(Error::InvalidChannel(format!(
                "Unknown clock source: {}",
                source
            )));
        }
        self.settings.clock_source = source.to_string();
        Ok(())
    }

    fn readable_device_settings(
        &mut self,
    ) -> Result<Option<crate::fireface::device::ReadableState>, Error> {
        // The sparse readable path exists only on a unit without the
        // DSP surface; a DSP unit's readable state comes from its full
        // dump, not from this snapshot.
        if self.profile.dsp {
            return Ok(None);
        }
        Ok(Some(self.readable_state()))
    }

    fn capture_scene(&self) -> Scene {
        Scene {
            name: "Untitled".into(),
            model: self.model_name.clone(),
            matrix_overrides: Vec::new(),
            inputs: self.inputs.clone(),
            playbacks: self.playbacks.clone(),
            outputs: self.outputs.clone(),
            settings: self.settings.clone(),
            main_sends: Vec::new(),
        }
    }

    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error> {
        scene.check_compatible(&self.model_name)?;
        self.inputs = scene.inputs.clone();
        self.playbacks = scene.playbacks.clone();
        self.outputs = scene.outputs.clone();
        self.settings = scene.settings.clone();
        self.cell_mutes.clear();
        Ok(())
    }

    fn poll_events(&mut self) -> Result<(), Error> {
        self.update_meters();
        Ok(())
    }
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn babyface_classic_mock_uses_profile_topology_and_capabilities() {
        let dev = MockDevice::open_babyface_classic().unwrap();
        assert!(dev.is_babyface_classic());
        assert_eq!(dev.inputs().len(), 10);
        assert_eq!(dev.playbacks().len(), 12);
        assert_eq!(dev.outputs().len(), 12);
        assert!(!dev.capabilities().eq);
        assert!(!dev.capabilities().dynamics);
        assert!(!dev.capabilities().fx);
        assert!(dev.capabilities().input_phantom);
        assert_eq!(dev.inputs()[0].gain_max, Some(20));
        assert!(!dev.inputs()[0].has_instrument);
        assert!(dev.inputs()[1].has_instrument);
    }

    #[test]
    fn babyface_output_balance_is_derived_from_the_volumes() {
        // TMFX folds the Babyface output pan leaf into the per-channel
        // masters (no balance register), like the UC.
        let mut dev = MockDevice::open_babyface_classic().unwrap();
        assert!(dev.output_balance_supported());
        dev.set_output_volume(0, 0, 1.0).unwrap();
        dev.set_pan(ChannelId::Output(0), 0, -50).unwrap();
        let left = dev.outputs()[0].volume;
        let right = dev.outputs()[1].volume;
        assert!(left > right, "left {left} must exceed right {right} at L50");
        assert_eq!(dev.pan(ChannelId::Output(0), 0).unwrap(), -50);
    }

    #[test]
    fn test_open_creates_correct_number_of_channels() {
        let dev = MockDevice::open_ucx().unwrap();
        assert_eq!(dev.inputs().len(), 18);
        assert_eq!(dev.playbacks().len(), 18);
    }

    #[test]
    fn the_fireface_instrument_inputs_use_the_pad_or_level_switch() {
        for dev in [MockDevice::open_ucx().unwrap(), MockDevice::open_uc().unwrap()] {
            assert_eq!(dev.inputs()[2].channel_type, ChannelType::Instrument);
            assert_eq!(dev.inputs()[3].channel_type, ChannelType::Instrument);
            assert!(dev.inputs()[2].sensitivity.is_none());
            assert!(dev.inputs()[3].sensitivity.is_none());
            for input in &dev.inputs()[4..8] {
                assert_eq!(input.channel_type, ChannelType::Line);
            }
        }
    }

    #[test]
    fn the_ucx_mock_carries_eq_and_dynamics_on_every_channel() {
        let dev = MockDevice::open_ucx().unwrap();
        assert_eq!(dev.inputs().len(), 18);
        assert!(dev.inputs().iter().all(|c| c.dynamics.is_some()));
        assert!(dev.inputs().iter().all(|c| c.eq.is_some()));
        assert!(dev.outputs().iter().all(|c| c.dynamics.is_some()));
        assert!(dev.outputs().iter().all(|c| c.eq.is_some()));
        assert!(dev.capabilities().fx);
        assert!(dev.capabilities().dynamics);

        // The UC mock answers with the UC's gated feature set, so the UI it
        // shows is the one the real UC gets.
        let uc = MockDevice::open_uc().unwrap();
        assert!(uc.is_uc() && !uc.is_ucx());
        // The second personalities classify by profile id, not by
        // pointer equality with the first personality's profile.
        let uc_ap = MockDevice::open_for_slug("uc_ap").expect("uc_ap mock").expect("uc_ap opens");
        assert!(uc_ap.is_uc() && !uc_ap.is_ucx());
        let ucx_if5 = MockDevice::open_for_slug("ucx_if5").expect("ucx_if5 mock").expect("ucx_if5 opens");
        assert!(ucx_if5.is_ucx() && !ucx_if5.is_uc());
        assert!(!uc.capabilities().protocol_features);
        assert!(!uc.capabilities().eq);
        assert!(!uc.capabilities().low_cut);
        assert!(!uc.capabilities().dynamics);
        assert!(!uc.capabilities().fx);
        assert!(uc.inputs().iter().all(|c| c.dynamics.is_none()));
        assert!(uc.outputs().iter().all(|c| c.dynamics.is_none()));
        assert_eq!(uc.inputs().len(), 18);
    }

    #[test]
    fn protocol_features_follows_the_flag() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_protocol_features(true);
        assert!(dev.protocol_features());
        dev.set_protocol_features(false);
        assert!(
            !dev.protocol_features(),
            "the class-compliant personality has none of RME's own protocol features"
        );
    }

    #[test]
    fn every_profile_mock_conforms_to_its_profile_row() {
        // One table-driven pass over the whole profile spec table: the
        // mock built from a row must answer with that row's identity,
        // counts, capabilities and matrix mapping — no second model
        // list and no per-model answers in the mock.
        for profile in crate::profiles::ALL {
            let label = profile.id.label();
            let dev = MockDevice::open_with(profile).unwrap();
            assert_eq!(dev.profile_id(), Some(profile.id), "{label}");
            assert_eq!(
                dev.model_name(),
                format!("{} (mock)", profile.model_name),
                "{label}"
            );
            assert_eq!(dev.inputs().len(), profile.input_count(), "{label}");
            assert_eq!(
                dev.playbacks().len(),
                profile.channels.playback_pairs.len() * 2,
                "{label}"
            );
            assert_eq!(
                dev.outputs().len(),
                profile.output_pair_count() * 2,
                "{label}"
            );
            assert_eq!(dev.meters().unwrap().len(), profile.input_count(), "{label}");
            assert_eq!(
                dev.playback_meters().len(),
                profile.output_pair_count() * 2,
                "{label}"
            );

            // Capabilities are the profile row's, narrowed only by the
            // documented class-compliant personality switch: the
            // protocol answer follows the personality flag, and a
            // narrowed protocol profile loses eq/low_cut/loopback/
            // phase/stereo_split. A profile with no protocol features
            // by nature (the UC) keeps its own caps, like the real
            // backend (`MockDevice::capabilities`).
            let caps = dev.capabilities();
            let mut expected = profile.capabilities();
            expected.protocol_features = dev.protocol_features();
            expected.class_compliant = !dev.protocol_features();
            if !dev.protocol_features() && profile.capabilities().protocol_features {
                expected.eq = false;
                expected.low_cut = false;
                expected.loopback = false;
                expected.phase = false;
                expected.stereo_split = false;
            }
            assert_eq!(caps, expected, "{label}");
            assert_eq!(caps.midi_ports, profile.midi_ports, "{label}");
            assert_eq!(
                caps.output_balance_derived, profile.balance_derived,
                "{label}"
            );

            // Every supported-method answer agrees with the capability
            // set served beside it.
            assert_eq!(dev.low_cut_supported(), caps.low_cut, "{label}");
            assert_eq!(dev.phase_supported(), caps.phase, "{label}");
            assert_eq!(dev.loopback_supported(), caps.loopback, "{label}");
            assert_eq!(
                dev.stereo_split_supported(),
                caps.stereo_split,
                "{label}"
            );
            assert_eq!(
                dev.output_balance_supported(),
                caps.output_balance,
                "{label}"
            );
            assert_eq!(
                dev.matrix_cells_supported(),
                caps.matrix_cells,
                "{label}"
            );
            assert_eq!(dev.class_compliant(), caps.class_compliant, "{label}");

            // The matrix mapping is the profile output order, in both
            // directions, and the display-order flag is its identity.
            let order = profile.output_order();
            for pair in 0..profile.output_pair_count() {
                let dsp = order.iter().position(|&i| i == pair).unwrap_or(pair);
                assert_eq!(
                    dev.matrix_blocks_for_pair(pair),
                    [dsp * 2, dsp * 2 + 1],
                    "{label} pair {pair}"
                );
            }
            assert_eq!(
                dev.matrix_uses_display_order(),
                order.iter().enumerate().all(|(d, &i)| d == i),
                "{label}"
            );

            // The output strip default follows the profile row.
            for output in dev.outputs() {
                if profile.output_strip_level_is_ref_code {
                    assert_eq!(output.strip_level, output.ref_level as f32, "{label}");
                } else {
                    assert_eq!(output.strip_level, 1.0, "{label}");
                }
            }
        }
    }

    #[test]
    fn mock_level_options_and_avb_rates_follow_the_profile_law() {
        use crate::profile::ProfileId;
        // UCX II: +13/+19 dBu on inputs 3-8, nothing on 1/2.
        let mut ucx2 = MockDevice::open_for_profile(ProfileId::UcxIi).unwrap();
        assert_eq!(
            ucx2.input_level_options(2),
            vec![("+13dBu", 0), ("+19dBu", 1)]
        );
        assert_eq!(
            ucx2.input_level_options(7),
            vec![("+13dBu", 0), ("+19dBu", 1)]
        );
        assert!(ucx2.input_level_options(0).is_empty());
        assert!(ucx2.input_level_options(1).is_empty());
        assert!(ucx2.set_ref_level(3, 1).is_ok());
        assert_eq!(ucx2.inputs()[3].ref_level, 1);
        // Every offered code writes; an unoffered code is refused.
        for (_, code) in ucx2.input_level_options(4) {
            assert!(ucx2.set_ref_level(4, code).is_ok());
        }
        // UCX template on inputs 3/4 only.
        let ucx = MockDevice::open_ucx().unwrap();
        assert_eq!(ucx.input_level_options(2).len(), 3);
        assert!(ucx.input_level_options(4).is_empty());
        // Digiface AVB: six network-domain rates.
        let avb = MockDevice::open_for_profile(ProfileId::DigifaceAvb).unwrap();
        assert_eq!(
            avb.sample_rates(),
            &[44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
        );
        assert_eq!(ucx.sample_rates().len(), 9);
    }

    #[test]
    fn test_output_pair_count() {
        let dev = MockDevice::open_ucx().unwrap();
        assert_eq!(dev.output_pair_count(), 9);
    }

    #[test]
    fn the_ucx_mock_uses_the_profile_display_row_and_dsp_blocks() {
        let ucx = MockDevice::open_ucx().unwrap();
        assert_eq!(ucx.output_display_order(), vec![1, 2, 3, 0, 4, 5, 6, 7, 8]);
        assert_eq!(ucx.matrix_blocks_for_pair(0), [6, 7]);
        assert_eq!(ucx.matrix_blocks_for_pair(1), [0, 1]);
        assert_eq!(ucx.matrix_blocks_for_pair(3), [4, 5]);

        let uc = MockDevice::open_uc().unwrap();
        assert_eq!(uc.output_display_order(), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(uc.matrix_blocks_for_pair(3), [6, 7]);
    }

    #[test]
    fn the_ucx_mock_reads_a_dsp_block_through_its_internal_pair() {
        let mut dev = MockDevice::open_ucx().unwrap();
        // Internal pair 1 is AN 1/2 and its DSP blocks are 0 and 1.
        dev.set_volume(ChannelId::Input(0), 1, 0.5).unwrap();
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 0), Some(0.5));
        // DSP pair 3 is the internal Phones pair, which is unrouted.
        assert_eq!(dev.matrix_cell(ChannelId::Input(0), 6), None);
    }

    #[test]
    fn test_each_channel_has_per_output_volumes() {
        let dev = MockDevice::open_ucx().unwrap();
        for ch in dev.inputs() {
            assert_eq!(ch.volumes.len(), 9);
            assert_eq!(ch.pans.len(), 9);
        }
        for ch in dev.playbacks() {
            assert_eq!(ch.volumes.len(), 9);
            assert_eq!(ch.pans.len(), 9);
        }
    }

    #[test]
    fn test_per_output_volume() {
        let mut dev = MockDevice::open().unwrap();
        // Set volume for input 0 towards output 2 only
        dev.set_volume(ChannelId::Input(0), 2, 0.3).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 2).unwrap() - 0.3).abs() < 1e-6);
        // Other outputs stay unrouted (a factory input has no sends).
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.0).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(0), 5).unwrap() - 0.0).abs() < 1e-6);
    }

    #[test]
    fn test_per_output_pan() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_pan(ChannelId::Playback(0), 3, 50).unwrap();
        assert_eq!(dev.pan(ChannelId::Playback(0), 3).unwrap(), 50);
        assert_eq!(dev.pan(ChannelId::Playback(0), 0).unwrap(), 0);
    }

    #[test]
    fn test_volume_clamps_to_range() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_volume(ChannelId::Input(0), 0, 2.0).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 2.0).abs() < 1e-6);
        dev.set_volume(ChannelId::Input(0), 0, 2.5).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 2.0).abs() < 1e-6);
        dev.set_volume(ChannelId::Input(0), 0, -0.5).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.0).abs() < 1e-6);
    }

    #[test]
    fn test_invalid_channel_returns_error() {
        let mut dev = MockDevice::open().unwrap();
        let result = dev.set_volume(ChannelId::Input(99), 0, 0.5);
        assert!(result.is_err());
        let result = dev.set_volume(ChannelId::Input(0), 99, 0.5);
        assert!(result.is_err());
    }

    #[test]
    fn test_capture_and_apply_scene() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_volume(ChannelId::Input(0), 0, 0.25).unwrap();
        dev.set_pan(ChannelId::Playback(0), 1, 50).unwrap();

        let scene = dev.capture_scene();
        assert!((scene.inputs[0].volumes[0] - 0.25).abs() < 1e-6);
        assert_eq!(scene.playbacks[0].pans[1], 50);

        let mut dev2 = MockDevice::open().unwrap();
        dev2.apply_scene(&scene).unwrap();
        assert!((dev2.volume(ChannelId::Input(0), 0).unwrap() - 0.25).abs() < 1e-6);
        assert_eq!(dev2.pan(ChannelId::Playback(0), 1).unwrap(), 50);
    }

    #[test]
    fn test_poll_events_updates_meters() {
        let mut dev = MockDevice::open().unwrap();
        for v in dev.input_meters() {
            assert_eq!(*v, 0.0);
        }
        dev.poll_events().unwrap();
        let has_movement = dev.input_meters().iter().any(|v| *v > 0.0);
        assert!(has_movement);
    }

    #[test]
    fn test_meter_ranges() {
        let mut dev = MockDevice::open().unwrap();
        for _ in 0..100 {
            dev.poll_events().unwrap();
        }
        for v in dev.input_meters() {
            assert!(*v >= 0.0 && *v <= 1.0, "Meter {} out of range", v);
        }
        for v in dev.playback_meters() {
            assert!(*v >= 0.0 && *v <= 1.0, "Meter {} out of range", v);
        }
    }

    #[test]
    fn test_output_pair_linked_by_default() {
        let dev = MockDevice::open().unwrap();
        // No explicit entry yet — every pair reads as linked (TotalMix's
        // own default), not "false"/unset.
        for pair in 0..dev.output_pair_count() {
            assert!(dev.output_linked(pair));
        }
    }

    #[test]
    fn test_linked_output_volume_moves_both_channels() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_output_volume(0, 0, 0.5).unwrap();
        assert!((dev.volume(ChannelId::Output(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Output(1), 0).unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn test_split_output_volume_moves_only_the_selected_channel() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_output_linked(0, false).unwrap();
        assert!(!dev.output_linked(0));
        dev.set_output_volume(0, 0, 0.5).unwrap();
        dev.set_output_volume(0, 1, 0.25).unwrap();
        assert!((dev.volume(ChannelId::Output(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Output(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_linked_output_mute_and_solo_move_both_channels() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_output_mute(2, 0, true).unwrap();
        assert!(dev.mute(ChannelId::Output(4)).unwrap());
        assert!(dev.mute(ChannelId::Output(5)).unwrap());
        dev.set_output_solo(2, 1, true).unwrap();
        assert!(dev.solo(ChannelId::Output(4)).unwrap());
        assert!(dev.solo(ChannelId::Output(5)).unwrap());
    }

    #[test]
    fn test_input_pair_linked_by_default_and_moves_both_channels() {
        let mut dev = MockDevice::open().unwrap();
        assert!(dev.input_pair_linked(0));
        dev.set_input_volume(0, 0, 0, 0.5).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.5).abs() < 1e-6);
        dev.set_input_mute(0, 0, true).unwrap();
        assert!(dev.mute(ChannelId::Input(0)).unwrap());
        assert!(dev.mute(ChannelId::Input(1)).unwrap());
    }

    #[test]
    fn test_linked_input_pair_phantom_and_pad_move_both_channels() {
        // Previously missing: set_phantom/set_pad had no pair-aware
        // wrapper at all (unlike volume/mute/solo above), so toggling
        // 48V on a linked strip only ever touched its own channel —
        // found 2026-09-07.
        let mut dev = MockDevice::open().unwrap();
        assert!(dev.input_pair_linked(0));
        // Mock's own demo default starts both mics' phantom on (see
        // `open()`'s own comment) — normalize to off first, so setting
        // it back on below actually exercises the mirroring rather than
        // re-observing a default that was already true either way.
        dev.set_phantom(0, false).unwrap();
        dev.set_phantom(1, false).unwrap();

        dev.set_input_phantom(0, true).unwrap();
        assert!(dev.inputs()[0].phantom);
        assert!(
            dev.inputs()[1].phantom,
            "phantom must mirror across a linked pair"
        );

        dev.set_input_pad(0, true).unwrap();
        assert!(dev.inputs()[0].pad);
        assert!(dev.inputs()[1].pad, "pad must mirror across a linked pair");
    }

    #[test]
    fn test_linked_input_gain_keeps_the_right_side_independent() {
        let mut dev = MockDevice::open().unwrap();
        assert!(dev.input_pair_linked(0));
        dev.set_input_gain(0, 20).unwrap();
        dev.set_input_gain_right(0, 35).unwrap();
        assert_eq!(dev.inputs()[0].gain, Some(20));
        assert_eq!(
            dev.inputs()[1].gain,
            Some(0),
            "linked gain writes the left side only"
        );
        assert_eq!(dev.inputs()[0].gain_right, Some(35));
        dev.set_input_gain(0, 30).unwrap();
        assert_eq!(dev.inputs()[0].gain, Some(30));
        assert_eq!(
            dev.inputs()[1].gain,
            Some(0),
            "left gain does not touch the right side"
        );
        assert_eq!(
            dev.inputs()[0].gain_right,
            Some(35),
            "left gain keeps the right value"
        );
    }

    #[test]
    fn test_split_input_pair_phantom_moves_only_the_selected_channel() {
        let mut dev = MockDevice::open().unwrap();
        // Mock's own demo default starts both mics' phantom on (see
        // `open()`'s own comment) — normalize to a known baseline first
        // so this test isn't just re-asserting that default.
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_phantom(0, false).unwrap();
        dev.set_phantom(1, false).unwrap();

        dev.set_input_phantom(0, true).unwrap();
        assert!(dev.inputs()[0].phantom);
        assert!(!dev.inputs()[1].phantom);
    }

    #[test]
    fn test_split_input_pair_moves_only_the_selected_channel() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_input_volume(0, 0, 0, 0.5).unwrap();
        dev.set_input_volume(0, 1, 0, 0.25).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_input_link_keeps_split_levels_and_derives_balance_from_them() {
        let mut dev = MockDevice::open_uc().unwrap();
        dev.set_input_pair_linked(0, false).unwrap();
        assert_eq!(dev.pan(ChannelId::Input(0), 0).unwrap(), -100);
        assert_eq!(dev.pan(ChannelId::Input(1), 0).unwrap(), 100);

        dev.set_input_volume(0, 0, 0, 0.1).unwrap();
        dev.set_input_volume(0, 1, 0, 0.5).unwrap();
        dev.set_mute(ChannelId::Input(0), true).unwrap();
        dev.set_mute(ChannelId::Input(1), false).unwrap();

        dev.set_input_pair_linked(0, true).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.1).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!(dev.mute(ChannelId::Input(1)).unwrap());

        // The linked balance sets the quieter side, with the louder side
        // staying at the pair level.
        dev.set_input_balance(0, 0, -32).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.34).abs() < 1e-6);
    }

    #[test]
    fn test_linked_input_fader_applies_the_same_db_delta() {
        let mut dev = MockDevice::open_uc().unwrap();
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_input_volume(0, 0, 0, 0.1).unwrap();
        dev.set_input_volume(0, 1, 0, 0.5).unwrap();
        dev.set_input_pair_linked(0, true).unwrap();

        // Peak is 0.5; moving the linked fader to 0.25 scales both by 0.5.
        dev.set_input_volume(0, 0, 0, 0.25).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.05).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Input(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_input_link_keeps_phase_l_and_phase_r_independent() {
        let mut dev = MockDevice::open_uc().unwrap();
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_phase(0, true).unwrap();
        dev.set_phase(1, false).unwrap();
        dev.set_input_pair_linked(0, true).unwrap();
        assert!(dev.inputs()[0].phase);
        assert!(!dev.inputs()[1].phase);
    }

    #[test]
    fn test_eq_band_types_reject_device_specific_shelves() {
        let mut dev = MockDevice::open().unwrap();
        assert!(dev.set_eq_band_type(0, 0, EqBandType::HighShelf).is_err());
        assert!(dev.set_eq_band_type(0, 2, EqBandType::LowShelf).is_err());
        assert!(dev.set_eq_band_type(0, 1, EqBandType::LowPass).is_err());
        dev.set_eq_band_type(0, 0, EqBandType::LowShelf).unwrap();
        dev.set_eq_band_type(0, 2, EqBandType::LowPass).unwrap();
    }

    #[test]
    fn test_right_input_phase_and_gain_are_independent() {
        let mut dev = MockDevice::open().unwrap();
        let max = dev.inputs()[0].gain_max.unwrap_or(65);
        dev.set_input_phase_right(0, true).unwrap();
        dev.set_input_gain_right(0, max / 2).unwrap();
        assert!(dev.inputs()[0].phase_r);
        assert_eq!(dev.inputs()[0].gain_right, Some(max / 2));
        dev.set_input_phase_right(0, false).unwrap();
        assert!(!dev.inputs()[0].phase_r);
    }

    #[test]
    fn test_playback_link_preserves_split_volumes() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_playback_linked(0, false).unwrap();
        dev.set_pan(ChannelId::Playback(0), 0, -40).unwrap();
        dev.set_pan(ChannelId::Playback(1), 0, 60).unwrap();
        dev.set_playback_volume(0, 0, 0, 0.3).unwrap();
        dev.set_playback_volume(0, 1, 0, 0.7).unwrap();
        dev.set_playback_linked(0, true).unwrap();
        // Linking does not copy the left volume over the right one.  The
        // linked fader is a relative dB trim and displays the louder side.
        assert!((dev.volume(ChannelId::Playback(0), 0).unwrap() - 0.3).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Playback(1), 0).unwrap() - 0.7).abs() < 1e-6);

        dev.set_playback_balance(0, 0, -32).unwrap();
        assert!((dev.volume(ChannelId::Playback(0), 0).unwrap() - 0.7).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Playback(1), 0).unwrap() - 0.476).abs() < 1e-6);
    }

    #[test]
    fn test_linked_playback_fader_applies_the_same_db_delta() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_playback_linked(0, false).unwrap();
        dev.set_playback_volume(0, 0, 0, 0.1).unwrap();
        dev.set_playback_volume(0, 1, 0, 0.5).unwrap();
        dev.set_playback_linked(0, true).unwrap();

        // Peak is 0.5; moving the linked fader to 0.25 scales both by 0.5.
        dev.set_playback_volume(0, 0, 0, 0.25).unwrap();
        assert!((dev.volume(ChannelId::Playback(0), 0).unwrap() - 0.05).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Playback(1), 0).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_playback_linked_reads_split_flag_inverted() {
        let mut dev = MockDevice::open().unwrap();
        assert!(dev.playback_linked(0));
        dev.set_playback_volume(0, 0, 0, 0.5).unwrap();
        assert!((dev.volume(ChannelId::Playback(0), 0).unwrap() - 0.5).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Playback(1), 0).unwrap() - 0.5).abs() < 1e-6);

        dev.set_playback_linked(0, false).unwrap();
        assert!(!dev.playback_linked(0));
        assert!(dev.playbacks()[0].split);
        dev.set_playback_volume(0, 0, 0, 0.75).unwrap();
        dev.set_playback_volume(0, 1, 0, 0.1).unwrap();
        assert!((dev.volume(ChannelId::Playback(0), 0).unwrap() - 0.75).abs() < 1e-6);
        assert!((dev.volume(ChannelId::Playback(1), 0).unwrap() - 0.1).abs() < 1e-6);
    }

    #[test]
    fn test_mute_solo_toggle() {
        let mut dev = MockDevice::open().unwrap();
        assert!(!dev.mute(ChannelId::Input(0)).unwrap());
        assert!(!dev.solo(ChannelId::Playback(0)).unwrap());

        dev.set_mute(ChannelId::Input(0), true).unwrap();
        assert!(dev.mute(ChannelId::Input(0)).unwrap());
        assert!(!dev.mute(ChannelId::Input(1)).unwrap()); // other channel unchanged

        dev.set_solo(ChannelId::Playback(0), true).unwrap();
        assert!(dev.solo(ChannelId::Playback(0)).unwrap());

        dev.set_mute(ChannelId::Input(99), true).unwrap_err();
        dev.set_solo(ChannelId::Playback(99), true).unwrap_err();
    }

    #[test]
    fn test_mute_solo_in_scene() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_mute(ChannelId::Input(0), true).unwrap();
        dev.set_solo(ChannelId::Playback(0), true).unwrap();

        let scene = dev.capture_scene();
        assert!(scene.inputs[0].mute);
        assert!(scene.playbacks[0].solo);

        let mut dev2 = MockDevice::open().unwrap();
        dev2.apply_scene(&scene).unwrap();
        assert!(dev2.mute(ChannelId::Input(0)).unwrap());
        assert!(dev2.solo(ChannelId::Playback(0)).unwrap());
    }

    #[test]
    fn test_serialize_scene_to_json() {
        let dev = MockDevice::open().unwrap();
        let scene = dev.capture_scene();
        let json = scene.to_json().unwrap();
        let restored = Scene::from_json(&json).unwrap();
        assert_eq!(restored.inputs.len(), scene.inputs.len());
    }

    #[test]
    fn test_first_inputs_have_phantom() {
        let dev = MockDevice::open().unwrap();
        assert!(dev.inputs()[0].phantom);
        assert!(dev.inputs()[1].phantom);
        assert!(!dev.inputs()[2].phantom);
    }

    #[test]
    fn test_captured_scene_is_tagged_with_model() {
        let dev = MockDevice::open().unwrap();
        let scene = dev.capture_scene();
        assert_eq!(scene.model, dev.model_name());
    }

    #[test]
    fn test_apply_scene_rejects_model_mismatch() {
        let mut dev = MockDevice::open().unwrap();
        let mut scene = dev.capture_scene();
        scene.model = "Some Other RME Device".into();

        let err = dev.apply_scene(&scene).unwrap_err();
        assert!(matches!(err, Error::SceneModelMismatch { .. }));
    }

    #[test]
    fn test_dim_toggle() {
        let mut dev = MockDevice::open().unwrap();
        assert!(!dev.settings().dim);
        dev.set_dim(true).unwrap();
        assert!(dev.settings().dim);
    }

    #[test]
    fn test_eq_band_params_clamp_and_persist() {
        let mut dev = MockDevice::open().unwrap();
        dev.set_eq_band_type(0, 1, EqBandType::Bell).unwrap();
        dev.set_eq_band_freq(0, 1, 30_000).unwrap(); // clamps to 20_000
        dev.set_eq_band_q(0, 1, 50.0).unwrap(); // clamps to 10.0
        dev.set_eq_band_gain(0, 1, 100.0).unwrap(); // clamps to 24.0

        let band = dev.inputs()[0].eq.unwrap().bands[1];
        assert_eq!(band.band_type, EqBandType::Bell);
        assert_eq!(band.freq_hz, 20_000);
        assert!((band.q - 10.0).abs() < 1e-6);
        assert!((band.gain_db - 24.0).abs() < 1e-6);

        assert!(dev.set_eq_band_type(0, 3, EqBandType::Bell).is_err());
    }

    #[test]
    fn test_apply_scene_accepts_legacy_scene_with_no_model() {
        let mut dev = MockDevice::open().unwrap();
        let mut scene = dev.capture_scene();
        scene.model = String::new(); // simulates a scene saved before `model` existed
        scene.inputs[0].volumes[0] = 0.42;

        dev.apply_scene(&scene).unwrap();
        assert!((dev.volume(ChannelId::Input(0), 0).unwrap() - 0.42).abs() < 1e-6);
    }

    fn db(v: f32) -> f32 {
        10f32.powf(v / 20.0)
    }

    #[test]
    fn test_relink_folds_a_linked_pair_to_the_geometric_mean() {
        let mut dev = MockDevice::open_uc().unwrap();
        dev.set_output_linked(0, false).unwrap();
        // Split block displays 0 dB and -20 dB, i.e. device gains -6.02 and
        // -26.02 dB.
        for channel in [ChannelId::Input(4), ChannelId::Input(5)] {
            dev.set_matrix_cell(channel, 0, db(-6.02)).unwrap();
            dev.set_matrix_cell(channel, 1, db(-26.02)).unwrap();
        }
        dev.set_output_linked(0, true).unwrap();
        let volume = dev.volume(ChannelId::Input(4), 0).unwrap();
        assert!(
            (20.0 * volume.log10() + 16.02).abs() < 0.05,
            "level {}",
            20.0 * volume.log10()
        );
        assert_eq!(dev.pan(ChannelId::Input(4), 0).unwrap(), 0);
    }

    #[test]
    fn test_relink_folds_a_mono_source_to_energy_and_equal_power_pan() {
        let mut dev = MockDevice::open_uc().unwrap();
        dev.set_input_pair_linked(0, false).unwrap();
        dev.set_output_linked(0, false).unwrap();
        dev.set_matrix_cell(ChannelId::Input(0), 0, db(-12.0))
            .unwrap();
        dev.set_matrix_cell(ChannelId::Input(0), 1, db(-20.0))
            .unwrap();
        dev.set_output_linked(0, true).unwrap();
        let volume = dev.volume(ChannelId::Input(0), 0).unwrap();
        assert!(
            (20.0 * volume.log10() + 11.36).abs() < 0.05,
            "level {}",
            20.0 * volume.log10()
        );
        let pan = dev.pan(ChannelId::Input(0), 0).unwrap();
        assert!((pan as f32 + 51.8).abs() < 1.0, "pan {pan}");
    }
}
