//! Ordered device writes for one semantic action.
//!
//! The action layer builds a plan from semantic values.  Each step names the
//! device operation and, for a channel field, the driver-map row that encodes
//! the write.  The plan is the single place an action reaches the device, so
//! the input channel fields and the matrix-cell family share one executor.
//!
//! The existing coalescing control-I/O journal stays downstream of this
//! layer.  A plan expresses semantic order, guards and barriers; the journal
//! coalesces plain state writes and preserves the barriers.

use totalcontrol_core::channel::InputEq;
use totalcontrol_core::{
    ChannelId, Dynamics, Echo, Error, Reverb, RmeDevice, Scene, TalkbackConfig,
};

use crate::driver_map::DriverRow;
use crate::mixer_model::{Family, FieldId, Value, WriteOutcome};

/// One device operation in a plan.
#[derive(Clone, Debug)]
pub enum WriteOp {
    /// A channel field written through its driver-map row.
    Channel {
        family: Family,
        field: FieldId,
        channel: ChannelId,
        value: Value,
        row: DriverRow,
    },
    /// One mono matrix block level.
    MatrixCell {
        channel: ChannelId,
        block: usize,
        gain: f32,
    },
    /// The source fader record of a split destination.
    SplitSourceFader {
        channel: ChannelId,
        block: usize,
        gain: f32,
    },
    /// A matrix coefficient that bypasses the stored cell.
    MatrixCoefficient {
        channel: ChannelId,
        block: usize,
        gain: f32,
    },
    /// A stereo-pair send level.
    PairVolume {
        channel: ChannelId,
        pair: usize,
        gain: f32,
    },
    /// A stereo-pair pan.
    PairPan {
        channel: ChannelId,
        pair: usize,
        pan: i8,
    },
    /// A per-submix solo scope.
    Solo {
        channel: ChannelId,
        pair: usize,
        on: bool,
    },
    /// A channel-pair stereo link.
    Link {
        family: Family,
        pair: usize,
        linked: bool,
    },
    /// The global output-mute enable switch (UCX word `0x3d01`).
    OutputMuteEnable(bool),
    /// The active-monitor-pair word (UCX word `0x3d00`), written from
    /// the current Main/Speaker B assignments and switch state.
    ActivePairWord,
    /// Control Room Dim switch.
    Dim(bool),
    /// Control Room Dim with an explicit amount in dB.
    DimWith { on: bool, amount_db: f32 },
    /// Control Room Mono switch.
    Mono(bool),
    /// Control Room Mute FX switch.
    MuteFx(bool),
    /// Control Room Recall level in dB.
    MainRecall(f32),
    /// Control Room Speaker B switch.
    SpeakerB(bool),
    /// Control Room Speaker B link switch.
    SpeakerBLinked(bool),
    /// PFL mode and Solo/PFL exclusivity switches.
    PflMode { pfl: bool, exclusive: bool },
    /// Talkback switch with its source and dim configuration.
    Talkback { on: bool, config: TalkbackConfig },
    /// Control Room External Input switch with source pair and gain in dB.
    ExternalInput {
        on: bool,
        source: Option<usize>,
        gain_db: f32,
    },
    /// The global Reverb block.
    Reverb(Reverb),
    /// The global Echo block.
    Echo(Echo),
    /// Main Out assignment (internal pair order).
    MainOut(Option<usize>),
    /// Main Out B assignment (internal pair order).
    MainOutB(Option<usize>),
    /// The output pair receiving Cue/PFL.
    CueTarget(Option<usize>),
    /// Cue one mono output channel into the Cue/PFL target.
    Cue { channel: usize, on: bool },
    /// Set one input or playback PFL leaf.
    Pfl { channel: ChannelId, on: bool },
    /// Clear every active PFL leaf except one, without releasing the target.
    ClearPflExcept(ChannelId),
    /// Device clock source name ("Internal", "ADAT", …).
    ClockSource(String),
    /// Device sample rate in Hz.
    SampleRate(u32),
    /// Server-free idle device-rate write in Hz (driver SET_RATE,
    /// confirmed by readback).  Distinct from SampleRate, which
    /// follows the host stream and writes nothing on UC/ISO.
    SampleRateIdle(u32),
    /// Clock pitch/varispeed in percent.
    Pitch(f32),
    /// Input reference level code, channels 1–4 range.
    LineInRef(u16),
    /// Input reference level code, channels 5–8 range (UCX).
    LineInRef58(u16),
    /// Line output reference level code.
    LineOutRef(u16),
    /// Phones output reference level code.
    PhonesRef(u16),
    /// Global width value.
    Width(f32),
    /// AN1/2 (mic/line) selector switch.
    An12(bool),
    /// Input link switch (UC USB flag).
    InputLink(bool),
    /// EQ + D for record switch.
    EqForRecord(bool),
    /// Optical output format: `true` = SPDIF, `false` = ADAT.
    OpticalSpdif(bool),
    /// Fireface 802 FS Optical 1 output format: `true` = SPDIF,
    /// `false` = ADAT.
    Optical1Spdif(bool),
    /// Fireface 802 FS Optical 2 output format field value:
    /// 0 = ADAT, 1 = AES, 2 = SPDIF.
    Optical2Format(u16),
    /// Word clock termination switch.
    WordClockTermination(bool),
    /// Standalone-MIDI gate switch.
    StandaloneMidi(bool),
    /// Word clock single-speed switch.
    WordClockSingleSpeed(bool),
    /// SPDIF professional format switch.
    SpdifProfessional(bool),
    /// One channel mute leaf.
    Mute { channel: ChannelId, on: bool },
    /// One input preamp gain code.
    InputGain { channel: usize, gain: u32 },
    /// One input phantom switch.
    InputPhantom { channel: usize, on: bool },
    /// One input pad switch.
    InputPad { channel: usize, on: bool },
    /// One input instrument switch.
    InputInstrument { channel: usize, on: bool },
    /// One input AutoSet switch.
    Autoset { channel: usize, on: bool },
    /// One input M/S coding switch.
    InputMsProc { channel: usize, on: bool },
    /// One playback M/S coding switch.
    PlaybackMsProc { channel: usize, on: bool },
    /// One playback phase switch.
    PlaybackPhase { channel: usize, on: bool },
    /// One input phase switch.
    Phase { channel: usize, on: bool },
    /// One output phase switch.
    OutputPhase { channel: usize, on: bool },
    /// One channel reference level code.
    RefLevel { channel: usize, code: u16 },
    /// One channel width value.
    ChannelWidth { channel: ChannelId, width: f32 },
    /// One channel FX send level in dB.
    ChannelFxSend { channel: ChannelId, db: f32 },
    /// The whole input EQ block of one channel.
    ApplyInputEq { channel: usize, eq: InputEq },
    /// The whole output EQ block of one channel.
    OutputEq { channel: usize, eq: InputEq },
    /// The whole dynamics block of one channel.
    DynamicsBlock { channel: ChannelId, dynamics: Dynamics },
    /// One channel exclusive solo leaf.
    SoloLeaf { channel: ChannelId, on: bool },
    /// One per-submix solo scope.
    SoloAt { channel: ChannelId, pair: usize, on: bool },
    /// Silence or restore one matrix cell's effective send for an enabled
    /// mute group.  The stored cell level is not changed.
    CellMute { channel: ChannelId, block: usize, on: bool },
    /// One output fader side level (linear).
    OutputVolume { pair: usize, side: usize, volume: f32 },
    /// One channel trim in dB.
    Trim { channel: ChannelId, db: f32 },
    /// Clear every channel name on the device.
    ResetNames,
    /// Clear every routing in the device matrix.
    ClearAllRoutings,
    /// One output No Trim switch.
    NoTrim { channel: usize, on: bool },
    /// Apply a whole mixer scene to the device model (offline/mock
    /// mismatch comparison path; the live scene apply is a scripted
    /// plan through the normal action path).
    ApplyScene(Scene),
    /// Seal the journal: drain every earlier write before later steps
    /// run. The core journal's flush barrier, expressed in the plan.
    Barrier,
}

/// The semantic intent groups of the write plan
/// (`TOTALCONTROL-MIXER-STATE-SPEC.md` §11). `WriteOp::intent_name` maps
/// every variant into exactly one group; the match is exhaustive, so a
/// new variant cannot be added without choosing a group.
pub(crate) const INTENT_INVENTORY: [&str; 10] = [
    "SetField",
    "SetMatrixCell",
    "SetLink",
    "SetSoloScope",
    "SetMonitor",
    "SetFxBlock",
    "SetDeviceSetting",
    "ResetStep",
    "Barrier",
    "ApplyScene",
];

impl WriteOp {
    /// The §11 intent group of this operation.
    pub(crate) fn intent_name(&self) -> &'static str {
        match self {
            WriteOp::Channel { .. }
            | WriteOp::Mute { .. }
            | WriteOp::InputGain { .. }
            | WriteOp::InputPhantom { .. }
            | WriteOp::InputPad { .. }
            | WriteOp::InputInstrument { .. }
            | WriteOp::Autoset { .. }
            | WriteOp::InputMsProc { .. }
            | WriteOp::PlaybackMsProc { .. }
            | WriteOp::PlaybackPhase { .. }
            | WriteOp::Phase { .. }
            | WriteOp::OutputPhase { .. }
            | WriteOp::RefLevel { .. }
            | WriteOp::ChannelWidth { .. }
            | WriteOp::ChannelFxSend { .. }
            | WriteOp::Trim { .. }
            | WriteOp::NoTrim { .. }
            | WriteOp::OutputVolume { .. } => "SetField",
            WriteOp::MatrixCell { .. }
            | WriteOp::SplitSourceFader { .. }
            | WriteOp::MatrixCoefficient { .. }
            | WriteOp::PairVolume { .. }
            | WriteOp::PairPan { .. }
            | WriteOp::CellMute { .. } => "SetMatrixCell",
            WriteOp::Link { .. } => "SetLink",
            WriteOp::Solo { .. } | WriteOp::SoloLeaf { .. } | WriteOp::SoloAt { .. } => {
                "SetSoloScope"
            }
            WriteOp::OutputMuteEnable(..)
            | WriteOp::ActivePairWord
            | WriteOp::Dim(..)
            | WriteOp::DimWith { .. }
            | WriteOp::Mono(..)
            | WriteOp::MuteFx(..)
            | WriteOp::MainRecall(..)
            | WriteOp::SpeakerB(..)
            | WriteOp::SpeakerBLinked(..)
            | WriteOp::PflMode { .. }
            | WriteOp::Talkback { .. }
            | WriteOp::ExternalInput { .. }
            | WriteOp::CueTarget(..)
            | WriteOp::Cue { .. }
            | WriteOp::Pfl { .. }
            | WriteOp::ClearPflExcept(..)
            | WriteOp::MainOut(..)
            | WriteOp::MainOutB(..) => "SetMonitor",
            WriteOp::Reverb(..)
            | WriteOp::Echo(..)
            | WriteOp::ApplyInputEq { .. }
            | WriteOp::OutputEq { .. }
            | WriteOp::DynamicsBlock { .. } => "SetFxBlock",
            WriteOp::ClockSource(..)
            | WriteOp::SampleRate(..)
            | WriteOp::SampleRateIdle(..)
            | WriteOp::Pitch(..)
            | WriteOp::LineInRef(..)
            | WriteOp::LineInRef58(..)
            | WriteOp::LineOutRef(..)
            | WriteOp::PhonesRef(..)
            | WriteOp::Width(..)
            | WriteOp::An12(..)
            | WriteOp::InputLink(..)
            | WriteOp::EqForRecord(..)
            | WriteOp::OpticalSpdif(..)
            | WriteOp::Optical1Spdif(..)
            | WriteOp::Optical2Format(..)
            | WriteOp::WordClockTermination(..)
            | WriteOp::StandaloneMidi(..)
            | WriteOp::WordClockSingleSpeed(..)
            | WriteOp::SpdifProfessional(..) => "SetDeviceSetting",
            WriteOp::ResetNames | WriteOp::ClearAllRoutings => "ResetStep",
            WriteOp::Barrier => "Barrier",
            WriteOp::ApplyScene(..) => "ApplyScene",
        }
    }
}

/// The device writes one action needs.
#[derive(Clone, Debug, Default)]
pub struct WritePlan {
    ops: Vec<WriteOp>,
}

impl WritePlan {
    /// A plan with one channel-field write.
    pub fn set_channel(
        family: Family,
        field: FieldId,
        channel: ChannelId,
        value: Value,
        row: DriverRow,
    ) -> Self {
        Self {
            ops: vec![WriteOp::Channel {
                family,
                field,
                channel,
                value,
                row,
            }],
        }
    }

    /// A plan from an ordered device-operation list.
    pub fn from_ops(ops: Vec<WriteOp>) -> Self {
        Self { ops }
    }

    /// Add one operation to the end of the plan.
    pub fn push(&mut self, op: WriteOp) {
        self.ops.push(op);
    }

    /// Whether the plan reaches the device at all.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// The number of ordered device operations.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Execute the plan in order.
    ///
    /// The first step that does not succeed stops the plan; a later step is
    /// not attempted after a failed barrier.  A step that the device accepts
    /// but does not read back is `Divergent`.  The caller reconciles the
    /// result from the device read-back.
    pub fn execute<D: RmeDevice>(&self, device: &mut D) -> WriteOutcome {
        self.execute_with_progress(device).0
    }

    /// Execute the plan and return the index of the first step that did not
    /// reach its postcondition.  `None` means every step completed.
    pub fn execute_with_progress<D: RmeDevice>(
        &self,
        device: &mut D,
    ) -> (WriteOutcome, Option<usize>) {
        let mut outcome = WriteOutcome::Acked;
        for (index, op) in self.ops.iter().enumerate() {
            outcome = op.execute(device);
            if outcome != WriteOutcome::Acked {
                // A step may report an error after its observable effect
                // landed (for example a best-effort strip copy during a link
                // transition).  The verified postcondition decides when the
                // step has a readable device leaf.
                if !(op.can_verify() && op.verify(device)) {
                    return (outcome, Some(index));
                }
                outcome = WriteOutcome::Acked;
            }
            if op.can_verify() && !op.verify(device) {
                log::warn!("write step did not verify: {op:?}");
                return (WriteOutcome::Rejected, Some(index));
            }
        }
        (outcome, None)
    }
}

impl WriteOp {
    /// Whether the step has a readable device leaf for confirmation.
    fn can_verify(&self) -> bool {
        !matches!(
            self,
            WriteOp::Channel { .. }
                | WriteOp::SplitSourceFader { .. }
                | WriteOp::MatrixCoefficient { .. }
                | WriteOp::OutputMuteEnable(..)
                | WriteOp::ActivePairWord
                | WriteOp::Dim(..)
                | WriteOp::DimWith { .. }
                | WriteOp::Mono(..)
                | WriteOp::MuteFx(..)
                | WriteOp::MainRecall(..)
                | WriteOp::SpeakerB(..)
                | WriteOp::SpeakerBLinked(..)
                | WriteOp::PflMode { .. }
                | WriteOp::Talkback { .. }
                | WriteOp::ExternalInput { .. }
                | WriteOp::Reverb(..)
                | WriteOp::Echo(..)
                | WriteOp::MainOut(..)
                | WriteOp::MainOutB(..)
                | WriteOp::CueTarget(..)
                | WriteOp::Cue { .. }
                | WriteOp::Pfl { .. }
                | WriteOp::ClearPflExcept(..)
                | WriteOp::ClockSource(..)
                | WriteOp::SampleRate(..)
                | WriteOp::SampleRateIdle(..)
                | WriteOp::Pitch(..)
                | WriteOp::LineInRef(..)
                | WriteOp::LineInRef58(..)
                | WriteOp::LineOutRef(..)
                | WriteOp::PhonesRef(..)
                | WriteOp::Width(..)
                | WriteOp::An12(..)
                | WriteOp::InputLink(..)
                | WriteOp::EqForRecord(..)
                | WriteOp::OpticalSpdif(..)
                | WriteOp::Optical1Spdif(..)
                | WriteOp::Optical2Format(..)
                | WriteOp::WordClockTermination(..)
            | WriteOp::StandaloneMidi(..)
                | WriteOp::WordClockSingleSpeed(..)
                | WriteOp::SpdifProfessional(..)
                | WriteOp::Mute { .. }
                | WriteOp::InputGain { .. }
                | WriteOp::InputPhantom { .. }
                | WriteOp::InputPad { .. }
                | WriteOp::InputInstrument { .. }
                | WriteOp::Autoset { .. }
                | WriteOp::InputMsProc { .. }
                | WriteOp::PlaybackMsProc { .. }
            | WriteOp::PlaybackPhase { .. }
                | WriteOp::Phase { .. }
                | WriteOp::OutputPhase { .. }
                | WriteOp::RefLevel { .. }
                | WriteOp::ChannelWidth { .. }
                | WriteOp::ChannelFxSend { .. }
                | WriteOp::ApplyInputEq { .. }
                | WriteOp::OutputEq { .. }
                | WriteOp::DynamicsBlock { .. }
                | WriteOp::SoloLeaf { .. }
                | WriteOp::SoloAt { .. }
                | WriteOp::CellMute { .. }
                | WriteOp::OutputVolume { .. }
                | WriteOp::Trim { .. }
                | WriteOp::ResetNames
                | WriteOp::ClearAllRoutings
                | WriteOp::NoTrim { .. }
                | WriteOp::ApplyScene(..)
                | WriteOp::Barrier
        )
    }

    /// Execute one operation immediately and return the device result.
    ///
    /// Only operations whose device call is a single `RmeDevice` method
    /// returning a `Result` belong here; the gate submits these at the
    /// call site's exact position in the action. Channel operations go
    /// through their driver row in a plan and are rejected here.
    pub(crate) fn execute_raw<D: RmeDevice>(&self, device: &mut D) -> Result<(), Error> {
        match self {
            WriteOp::OutputMuteEnable(on) => device.set_output_mute_enable(*on),
            WriteOp::ActivePairWord => device.write_active_pair_word(),
            WriteOp::Dim(on) => device.set_dim(*on),
            WriteOp::DimWith { on, amount_db } => device.set_dim_with(*on, *amount_db),
            WriteOp::Mono(on) => device.set_mono(*on),
            WriteOp::MuteFx(on) => device.set_mute_fx(*on),
            WriteOp::MainRecall(db) => device.set_main_recall(*db),
            WriteOp::SpeakerB(on) => device.set_speaker_b(*on),
            WriteOp::SpeakerBLinked(on) => device.set_speaker_b_linked(*on),
            WriteOp::PflMode { pfl, exclusive } => device.set_pfl_mode(*pfl, *exclusive),
            WriteOp::Talkback { on, config } => device.set_talkback_with(*on, config),
            WriteOp::ExternalInput {
                on,
                source,
                gain_db,
            } => device.set_external_input(*on, *source, *gain_db),
            WriteOp::Reverb(reverb) => device.set_reverb(reverb),
            WriteOp::Echo(echo) => device.set_echo(echo),
            WriteOp::MainOut(pair) => device.set_main_out(*pair),
            WriteOp::MainOutB(pair) => device.set_main_out_b(*pair),
            WriteOp::CueTarget(pair) => device.set_cue_target(*pair),
            WriteOp::Cue { channel, on } => device.set_cue(*channel, *on),
            WriteOp::Pfl { channel, on } => device.set_pfl(*channel, *on),
            WriteOp::ClearPflExcept(channel) => {
                device.clear_pfl_except(*channel);
                Ok(())
            }
            WriteOp::ClockSource(source) => device.set_clock_source(source),
            WriteOp::SampleRate(rate) => device.set_sample_rate(*rate),
            WriteOp::SampleRateIdle(rate) => {
                device.set_sample_rate_idle(*rate).map(|_| ())
            }
            WriteOp::Pitch(percent) => device.set_pitch(*percent),
            WriteOp::LineInRef(code) => device.set_line_in_ref(*code),
            WriteOp::LineInRef58(code) => device.set_line_in_ref_58(*code),
            WriteOp::LineOutRef(code) => device.set_line_out_ref(*code),
            WriteOp::PhonesRef(code) => device.set_phones_ref(*code),
            WriteOp::Width(width) => device.set_width(*width),
            WriteOp::An12(on) => device.set_an12(*on),
            WriteOp::InputLink(on) => device.set_input_link(*on),
            WriteOp::EqForRecord(on) => device.set_eq_for_record(*on),
            WriteOp::OpticalSpdif(spdif) => device.set_optical_out_format(*spdif),
            WriteOp::Optical1Spdif(spdif) => device.set_optical1_format(*spdif),
            WriteOp::Optical2Format(format) => device.set_optical2_format(*format),
            WriteOp::WordClockTermination(on) => device.set_word_clock_termination(*on),
            WriteOp::StandaloneMidi(on) => device.set_standalone_midi(*on),
            WriteOp::WordClockSingleSpeed(on) => device.set_word_clock_single_speed(*on),
            WriteOp::SpdifProfessional(on) => device.set_spdif_professional(*on),
            WriteOp::Mute { channel, on } => device.set_mute(*channel, *on),
            WriteOp::InputGain { channel, gain } => device.set_input_gain(*channel, *gain),
            WriteOp::InputPhantom { channel, on } => device.set_input_phantom(*channel, *on),
            WriteOp::InputPad { channel, on } => device.set_input_pad(*channel, *on),
            WriteOp::InputInstrument { channel, on } => {
                device.set_input_instrument(*channel, *on)
            }
            WriteOp::Autoset { channel, on } => device.set_autoset(*channel, *on),
            WriteOp::InputMsProc { channel, on } => device.set_input_ms_proc(*channel, *on),
            WriteOp::PlaybackMsProc { channel, on } => {
                device.set_playback_ms_proc(*channel, *on)
            }
            WriteOp::PlaybackPhase { channel, on } => {
                device.set_playback_phase(*channel, *on)
            }
            WriteOp::Phase { channel, on } => device.set_phase(*channel, *on),
            WriteOp::OutputPhase { channel, on } => device.set_output_phase(*channel, *on),
            WriteOp::RefLevel { channel, code } => device.set_ref_level(*channel, *code),
            WriteOp::ChannelWidth { channel, width } => {
                device.set_channel_width(*channel, *width)
            }
            WriteOp::ChannelFxSend { channel, db } => device.set_channel_fx_send(*channel, *db),
            WriteOp::ApplyInputEq { channel, eq } => device.apply_input_eq(*channel, eq),
            WriteOp::OutputEq { channel, eq } => device.set_output_eq(*channel, eq),
            WriteOp::DynamicsBlock { channel, dynamics } => {
                device.set_dynamics(*channel, dynamics)
            }
            WriteOp::SoloLeaf { channel, on } => device.set_solo(*channel, *on),
            WriteOp::SoloAt { channel, pair, on } => device.set_solo_at(*channel, *pair, *on),
            WriteOp::CellMute { channel, block, on } => {
                device.set_cell_mute(*channel, *block, *on)
            }
            WriteOp::OutputVolume { pair, side, volume } => {
                device.set_output_volume(*pair, *side, *volume)
            }
            WriteOp::Trim { channel, db } => device.set_trim(*channel, *db),
            WriteOp::ResetNames => device.reset_names(),
            WriteOp::ClearAllRoutings => {
                device.clear_all_routings();
                Ok(())
            }
            WriteOp::NoTrim { channel, on } => device.set_no_trim(*channel, *on),
            WriteOp::ApplyScene(scene) => device.apply_scene(scene),
            WriteOp::Barrier => device.flush_control_writes(),
            WriteOp::MatrixCell { channel, block, gain } => {
                device.set_matrix_cell(*channel, *block, *gain)
            }
            WriteOp::PairVolume { channel, pair, gain } => {
                device.set_volume(*channel, *pair, *gain)
            }
            WriteOp::Link {
                family,
                pair,
                linked,
            } => match family {
                Family::Input => device.set_input_pair_linked(*pair, *linked),
                Family::Playback => device.set_playback_linked(*pair, *linked),
                Family::Output => device.set_output_linked(*pair, *linked),
            },
            _ => Err(Error::InvalidChannel(
                "operation is plan-only, not an immediate gate operation".into(),
            )),
        }
    }
    fn execute<D: RmeDevice>(&self, device: &mut D) -> WriteOutcome {
        let result = match self {
            WriteOp::Channel {
                channel,
                value,
                row,
                ..
            } => {
                return row.execute(device, *channel, value.clone());
            }
            WriteOp::MatrixCell {
                channel,
                block,
                gain,
            } => device.set_matrix_cell(*channel, *block, *gain),
            WriteOp::SplitSourceFader {
                channel,
                block,
                gain,
            } => device.set_split_source_fader(*channel, *block, *gain),
            WriteOp::MatrixCoefficient {
                channel,
                block,
                gain,
            } => device.set_matrix_coefficient(*channel, *block, *gain),
            WriteOp::PairVolume {
                channel,
                pair,
                gain,
            } => device.set_volume(*channel, *pair, *gain),
            WriteOp::PairPan {
                channel,
                pair,
                pan,
            } => device.set_pan(*channel, *pair, *pan),
            WriteOp::Solo {
                channel,
                pair,
                on,
            } => device.set_solo_at(*channel, *pair, *on),
            WriteOp::CellMute {
                channel,
                block,
                on,
            } => device.set_cell_mute(*channel, *block, *on),
            WriteOp::Link {
                family,
                pair,
                linked,
            } => match family {
                Family::Input => device.set_input_pair_linked(*pair, *linked),
                Family::Playback => device.set_playback_linked(*pair, *linked),
                Family::Output => device.set_output_linked(*pair, *linked),
            },
            WriteOp::OutputMuteEnable(..)
            | WriteOp::ActivePairWord
            | WriteOp::Dim(..)
            | WriteOp::DimWith { .. }
            | WriteOp::Mono(..)
            | WriteOp::MuteFx(..)
            | WriteOp::MainRecall(..)
            | WriteOp::SpeakerB(..)
            | WriteOp::SpeakerBLinked(..)
            | WriteOp::PflMode { .. }
            | WriteOp::Talkback { .. }
            | WriteOp::ExternalInput { .. }
            | WriteOp::Reverb(..)
            | WriteOp::Echo(..)
            | WriteOp::MainOut(..)
            | WriteOp::MainOutB(..)
            | WriteOp::CueTarget(..)
            | WriteOp::Cue { .. }
            | WriteOp::Pfl { .. }
            | WriteOp::ClearPflExcept(..)
            | WriteOp::ClockSource(..)
            | WriteOp::SampleRate(..)
            | WriteOp::SampleRateIdle(..)
            | WriteOp::Pitch(..)
            | WriteOp::LineInRef(..)
            | WriteOp::LineInRef58(..)
            | WriteOp::LineOutRef(..)
            | WriteOp::PhonesRef(..)
            | WriteOp::Width(..)
            | WriteOp::An12(..)
            | WriteOp::InputLink(..)
            | WriteOp::EqForRecord(..)
            | WriteOp::OpticalSpdif(..)
            | WriteOp::Optical1Spdif(..)
            | WriteOp::Optical2Format(..)
            | WriteOp::WordClockTermination(..)
            | WriteOp::StandaloneMidi(..)
            | WriteOp::WordClockSingleSpeed(..)
            | WriteOp::SpdifProfessional(..)
            | WriteOp::Mute { .. }
            | WriteOp::InputGain { .. }
            | WriteOp::InputPhantom { .. }
            | WriteOp::InputPad { .. }
            | WriteOp::InputInstrument { .. }
            | WriteOp::Autoset { .. }
            | WriteOp::InputMsProc { .. }
            | WriteOp::PlaybackMsProc { .. }
            | WriteOp::PlaybackPhase { .. }
            | WriteOp::Phase { .. }
            | WriteOp::OutputPhase { .. }
            | WriteOp::RefLevel { .. }
            | WriteOp::ChannelWidth { .. }
            | WriteOp::ChannelFxSend { .. }
            | WriteOp::ApplyInputEq { .. }
            | WriteOp::OutputEq { .. }
            | WriteOp::DynamicsBlock { .. }
            | WriteOp::SoloLeaf { .. }
            | WriteOp::SoloAt { .. }
            | WriteOp::OutputVolume { .. }
            | WriteOp::Trim { .. }
            | WriteOp::ResetNames
            | WriteOp::ClearAllRoutings
            | WriteOp::NoTrim { .. }
            | WriteOp::ApplyScene(..)
            | WriteOp::Barrier => self.execute_raw(device),
        };
        match result {
            Ok(()) => WriteOutcome::Acked,
            Err(error) => {
                log::warn!("device write failed: {error}");
                WriteOutcome::TimedOut
            }
        }
    }

    /// Whether the device holds the value the step wrote.
    ///
    /// A step with no readable leaf (the split-source fader and the matrix
    /// coefficient) is accepted from the write result; its cell leaf is
    /// confirmed by the action's cell read-back.
    fn verify<D: RmeDevice>(&self, device: &D) -> bool {
        const EPSILON: f32 = 1e-3;
        match self {
            WriteOp::Channel { .. } => true,
            WriteOp::MatrixCell {
                channel,
                block,
                gain,
            } => match device.matrix_cell(*channel, *block) {
                Some(actual) => (actual - *gain).abs() <= EPSILON,
                None => *gain <= EPSILON,
            },
            WriteOp::SplitSourceFader { .. }
            | WriteOp::MatrixCoefficient { .. }
            | WriteOp::OutputMuteEnable(..)
            | WriteOp::ActivePairWord
            | WriteOp::Dim(..)
            | WriteOp::DimWith { .. }
            | WriteOp::Mono(..)
            | WriteOp::MuteFx(..)
            | WriteOp::MainRecall(..)
            | WriteOp::SpeakerB(..)
            | WriteOp::SpeakerBLinked(..)
            | WriteOp::PflMode { .. }
            | WriteOp::Talkback { .. }
            | WriteOp::ExternalInput { .. }
            | WriteOp::Reverb(..)
            | WriteOp::Echo(..)
            | WriteOp::MainOut(..)
            | WriteOp::MainOutB(..)
            | WriteOp::CueTarget(..)
            | WriteOp::Cue { .. }
            | WriteOp::Pfl { .. }
            | WriteOp::ClearPflExcept(..)
            | WriteOp::ClockSource(..)
            | WriteOp::SampleRate(..)
            | WriteOp::SampleRateIdle(..)
            | WriteOp::Pitch(..)
            | WriteOp::LineInRef(..)
            | WriteOp::LineInRef58(..)
            | WriteOp::LineOutRef(..)
            | WriteOp::PhonesRef(..)
            | WriteOp::Width(..)
            | WriteOp::An12(..)
            | WriteOp::InputLink(..)
            | WriteOp::EqForRecord(..)
            | WriteOp::OpticalSpdif(..)
            | WriteOp::Optical1Spdif(..)
            | WriteOp::Optical2Format(..)
            | WriteOp::WordClockTermination(..)
            | WriteOp::StandaloneMidi(..)
            | WriteOp::WordClockSingleSpeed(..)
            | WriteOp::SpdifProfessional(..)
            | WriteOp::Mute { .. }
            | WriteOp::InputGain { .. }
            | WriteOp::InputPhantom { .. }
            | WriteOp::InputPad { .. }
            | WriteOp::InputInstrument { .. }
            | WriteOp::Autoset { .. }
            | WriteOp::InputMsProc { .. }
            | WriteOp::PlaybackMsProc { .. }
            | WriteOp::PlaybackPhase { .. }
            | WriteOp::Phase { .. }
            | WriteOp::OutputPhase { .. }
            | WriteOp::RefLevel { .. }
            | WriteOp::ChannelWidth { .. }
            | WriteOp::ChannelFxSend { .. }
            | WriteOp::ApplyInputEq { .. }
            | WriteOp::OutputEq { .. }
            | WriteOp::DynamicsBlock { .. }
            | WriteOp::SoloLeaf { .. }
            | WriteOp::SoloAt { .. }
            | WriteOp::CellMute { .. }
            | WriteOp::OutputVolume { .. }
            | WriteOp::Trim { .. }
            | WriteOp::ResetNames
            | WriteOp::ClearAllRoutings
            | WriteOp::NoTrim { .. }
            | WriteOp::ApplyScene(..)
            | WriteOp::Barrier => true,
            WriteOp::PairVolume {
                channel,
                pair,
                gain,
            } => device
                .volume(*channel, *pair)
                .map(|actual| (actual - *gain).abs() <= EPSILON)
                .unwrap_or(*gain <= EPSILON),
            WriteOp::PairPan {
                channel,
                pair,
                pan,
            } => device
                .pan(*channel, *pair)
                .map(|actual| actual == *pan)
                .unwrap_or(false),
            WriteOp::Solo {
                channel,
                pair,
                on,
            } => device
                .solo_at(*channel, *pair)
                .map(|actual| actual == *on)
                .unwrap_or(false),
            WriteOp::Link {
                family,
                pair,
                linked,
            } => {
                let actual = match family {
                    Family::Input => device.input_pair_linked(*pair),
                    Family::Playback => device.playback_linked(*pair),
                    Family::Output => device.output_linked(*pair),
                };
                actual == *linked
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_map::{DeviceWrite, Readback};
    use totalcontrol_core::mock::MockDevice;

    fn mute_row(write: DeviceWrite) -> DriverRow {
        DriverRow {
            family: Family::Input,
            field: FieldId::Mute,
            write,
            readback: Readback::Device,
            note: "test",
        }
    }

    #[test]
    fn an_input_mute_step_reaches_the_device() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        assert!(!device.inputs()[0].mute);
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(0),
            Value::Bool(true),
            mute_row(DeviceWrite::UcxChannel { offset: 0 }),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Acked);
        assert!(device.inputs()[0].mute);
    }

    #[test]
    fn an_input_phase_step_reaches_the_device() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        assert!(!device.inputs()[0].phase);
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Phase,
            ChannelId::Input(0),
            Value::Bool(true),
            DriverRow {
                family: Family::Input,
                field: FieldId::Phase,
                write: DeviceWrite::UcxChannel { offset: 0x06 },
                readback: Readback::Device,
                note: "test",
            },
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Acked);
        assert!(device.inputs()[0].phase);
    }

    #[test]
    fn a_matrix_cell_step_reaches_the_device() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::from_ops(vec![WriteOp::MatrixCell {
            channel: ChannelId::Input(0),
            block: 2,
            gain: 0.5,
        }]);
        assert_eq!(plan.execute(&mut device), WriteOutcome::Acked);
        assert_eq!(
            device.matrix_cell(ChannelId::Input(0), 2),
            Some(0.5)
        );
    }

    #[test]
    fn a_matrix_step_that_the_device_clamps_is_rejected() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::from_ops(vec![WriteOp::MatrixCell {
            channel: ChannelId::Input(0),
            block: 2,
            gain: 3.0,
        }]);
        assert_eq!(plan.execute(&mut device), WriteOutcome::Rejected);
    }

    #[test]
    fn a_failed_matrix_step_is_not_acknowledged() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::from_ops(vec![WriteOp::MatrixCell {
            channel: ChannelId::Input(0),
            block: 999,
            gain: 0.5,
        }]);
        assert_eq!(plan.execute(&mut device), WriteOutcome::TimedOut);
    }

    #[test]
    fn an_unsupported_path_is_rejected() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(0),
            Value::Bool(true),
            mute_row(DeviceWrite::Unsupported),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Rejected);
        assert!(!device.inputs()[0].mute);
    }

    /// Ratchet for the device-write funnel migration
    /// (`docs/work/PROTOCOL-STORAGE-MIGRATION.md`).
    ///
    /// Counts, per production source file, the lines that call a device
    /// write method directly. A line counts when it calls a write-method
    /// name on a `device` receiver (`device.set_…`, `device_mut().set_…`,
    /// `device().set_…`), or when a line starting with `.set_…`-style
    /// continuation follows a line ending in a device receiver. Method
    /// names the gate itself exposes as lifecycle passthroughs
    /// (`begin_connect_capture`, `flush_control_writes`, parsed from
    /// `device_gate.rs`) do not count. Production code ends at the first
    /// `#[cfg(test)]` line. `write_plan.rs`, `driver_map.rs` and
    /// `device_gate.rs` are the funnel itself and are excluded. The
    /// legacy GUI is out of scope and not scanned.
    ///
    /// Any counted line means a direct device write bypassed the gate:
    /// route it through `submit`/`submit_now` instead. The baseline is
    /// zero and must stay zero.
    #[test]
    fn direct_device_write_census_matches_baseline() {
        const VERBS: [&str; 11] = [
            ".set_",
            ".apply_",
            ".write_",
            ".clear_",
            ".reset_",
            ".flush_",
            ".begin_",
            ".store_",
            ".fold_",
            ".split_",
            ".refresh_",
        ];
        const BASELINE: [(&str, usize); 0] = [];

        fn method_name(after_dot: &str) -> Option<String> {
            let name: String = after_dot
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if name.is_empty() {
                None
            } else {
                Some(name)
            }
        }

        fn is_write_name(name: &str) -> bool {
            VERBS.iter().any(|verb| name.starts_with(&verb[1..]))
        }

        /// The write-method name called on a device receiver in this line.
        fn direct_verb(line: &str) -> Option<String> {
            let mut rest = line;
            while let Some(at) = rest.find("device") {
                let after = &rest[at + "device".len()..];
                let after = after
                    .strip_prefix("_mut()")
                    .or_else(|| after.strip_prefix("()"))
                    .unwrap_or(after);
                if let Some(after_dot) = after.strip_prefix('.') {
                    if let Some(name) = method_name(after_dot) {
                        if is_write_name(&name) {
                            return Some(name);
                        }
                    }
                }
                rest = &rest[at + "device".len()..];
            }
            None
        }

        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");

        // Gate lifecycle passthroughs do not count as direct writes.
        let gate_text =
            std::fs::read_to_string(src.join("device_gate.rs")).expect("read device_gate.rs");
        let passthrough: Vec<String> = gate_text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("pub fn "))
            .filter_map(|rest| rest.split('(').next())
            .map(|name| name.trim().to_string())
            .filter(|name| {
                !matches!(
                    name.as_str(),
                    "new" | "submit" | "submit_now" | "as_device" | "as_device_mut"
                )
            })
            .collect();

        let mut actual: Vec<(String, usize)> = Vec::new();
        for entry in std::fs::read_dir(&src).expect("read server src").flatten() {
            let path = entry.path();
            if path.extension().map(|e| e != "rs").unwrap_or(true) {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name == "write_plan.rs" || name == "driver_map.rs" || name == "device_gate.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source file");
            let mut lines: Vec<&str> = Vec::new();
            for line in text.lines() {
                if line.trim() == "#[cfg(test)]" {
                    break;
                }
                lines.push(line);
            }
            let mut count = 0;
            let mut previous: Option<&str> = None;
            for line in &lines {
                let mut verb = direct_verb(line);
                if verb.is_none() {
                    let trimmed = line.trim_start();
                    if let Some(after_dot) = trimmed.strip_prefix('.') {
                        if let Some(name) = method_name(after_dot) {
                            if is_write_name(&name) {
                                if let Some(prev) = previous.map(str::trim_end) {
                                    if prev.ends_with("device")
                                        || prev.ends_with("device_mut()")
                                        || prev.ends_with("device()")
                                    {
                                        verb = Some(name);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(verb) = verb {
                    if !passthrough.iter().any(|name| name == &verb) {
                        count += 1;
                    }
                }
                if !line.trim().is_empty() {
                    previous = Some(line);
                }
            }
            if count > 0 {
                actual.push((name, count));
            }
        }
        actual.sort();
        let expected: Vec<(String, usize)> = BASELINE
            .iter()
            .map(|(name, count)| (name.to_string(), *count))
            .collect();
        assert_eq!(
            actual, expected,
            "direct device write census changed; new direct writes must go \
             through the gate, reductions must lower the baseline"
        );
        assert_eq!(actual.iter().map(|(_, count)| count).sum::<usize>(), 0);
    }

    #[test]
    fn every_intent_group_is_in_the_inventory() {
        let scene = {
            let mut device = MockDevice::open_ucx().expect("mock opens");
            device.capture_scene()
        };
        let samples = [
            WriteOp::Mute {
                channel: ChannelId::Input(0),
                on: true,
            },
            WriteOp::MatrixCell {
                channel: ChannelId::Input(0),
                block: 2,
                gain: 0.5,
            },
            WriteOp::Link {
                family: Family::Input,
                pair: 0,
                linked: true,
            },
            WriteOp::Solo {
                channel: ChannelId::Input(0),
                pair: 0,
                on: true,
            },
            WriteOp::Dim(true),
            WriteOp::DynamicsBlock {
                channel: ChannelId::Input(0),
                dynamics: Default::default(),
            },
            WriteOp::Pitch(0.0),
            WriteOp::ResetNames,
            WriteOp::Barrier,
            WriteOp::ApplyScene(scene),
        ];
        assert_eq!(samples.len(), INTENT_INVENTORY.len());
        for (index, op) in samples.iter().enumerate() {
            assert_eq!(
                op.intent_name(),
                INTENT_INVENTORY[index],
                "sample {index} must cover its inventory group in order"
            );
        }
    }

    #[test]
    fn a_barrier_step_flushes_through_immediate_execution() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        assert!(WriteOp::Barrier.execute_raw(&mut device).is_ok());
    }

    #[test]
    fn a_device_error_is_not_acknowledged() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(99),
            Value::Bool(true),
            mute_row(DeviceWrite::UcxChannel { offset: 0 }),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::TimedOut);
    }
}
