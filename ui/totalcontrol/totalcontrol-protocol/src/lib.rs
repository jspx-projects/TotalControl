//! Device protocol vocabulary and binding types.
//!
//! This crate is the pure-data layer of the device-write migration
//! (`docs/work/PROTOCOL-STORAGE-MIGRATION.md`): protocol classes, field
//! bindings, wire forms and codecs. It has no I/O. Encoding a value to
//! wire form is a pure function of a binding and a scalar. The machine
//! that executes bindings against the transport lives in
//! `totalcontrol-core`; the semantic model that consumes them lives in
//! `totalcontrol-mixer`, which re-exports [`Family`] and [`FieldId`]
//! from here.

/// One channel address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    Input,
    Playback,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldId {
    Label,
    Mute,
    Link,
    PreampGain,
    ChannelTrim,
    Phase,
    Width,
    MsCoding,
    Pfl,
    FxSend,
    FxReturn,
    Record,
    EqEnabled,
    DynamicsEnabled,
    ReferenceLevel,
    Status04,
    ChannelGain,
    Loopback,
    Status06,
    Status0b,
    Status0d,
    Status0e,
    Status10,
    Status14,
    NoTrim,
    MirrorTo,
    AutoSet,
    Phantom,
    Instrument,
    Pad,
    TalkbackSelect,
    LowCutEnabled,
    LowCutSlope,
    LowCutFreq,
    EqBand1Freq,
    EqBand1Q,
    EqBand1Gain,
    EqBand2Freq,
    EqBand2Q,
    EqBand2Gain,
    EqBand3Freq,
    EqBand3Q,
    EqBand3Gain,
    EqBand1Type,
    EqBand3Type,
    AutoLevelEnabled,
    AutoMaxGain,
    AutoHeadroom,
    AutoRise,
    CompGain,
    CompAttack,
    CompRelease,
    CompThreshold,
    CompRatio,
    ExpThreshold,
    ExpRatio,
    HideState,
    LayoutOpenClose,
    Reserved1,
    CellLevel,
    CellPan,
    CellFlags,
    OutputFaderLevel,
    OutputFaderBalance,
    OutputFaderProperty,
    OutputStripLevel,
    OutputStripBalance,
    MonitorLevel,
    MonitorMute,
    DimEnabled,
    DimLevel,
    RecallLevel,
    TalkbackSource,
    TalkbackEnabled,
    TalkbackDim,
    ListenbackSource,
    ListenbackDim,
    ExternalInputEnabled,
    ExternalInputSource,
    ExternalInputGain,
    MonitorAssignment,
    SpeakerBLink,
    SpeakerB,
    CueChannel,
    CueTo,
    MuteFx,
    Mono,
    PflMode,
    PflExclusive,
    SampleRate,
    ClockSource,
    Pitch,
    LineInRef,
    #[allow(non_camel_case_types)]
    LineInRef_58,
    LineOutRef,
    PhonesRef,
    ReverbEnabled,
    ReverbType,
    ReverbPreDelay,
    ReverbLowCut,
    ReverbHighCut,
    ReverbAttack,
    ReverbHold,
    ReverbRelease,
    ReverbRoomScale,
    ReverbTime,
    ReverbHighDamp,
    ReverbSmoothness,
    ReverbVolume,
    ReverbWidth,
    EchoEnabled,
    EchoType,
    EchoDelay,
    EchoFeedback,
    EchoHighCut,
    EchoVolume,
    EchoWidth,
}

/// A device protocol class. Keyed by class and transport, not by
/// marketing model: the UCX and UFX share one settings class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProtocolClass {
    Uc,
    UcxUfx,
}

/// One plain semantic scalar handed to a binding at execution time.
/// The gate converts the mixer's field value into this form; authority,
/// sync and persistence metadata stay in the mixer model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scalar {
    Bool(bool),
    Number(f32),
    Index(u32),
}

/// Whether the device can read a bound field back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readback {
    Device,
    None,
    Unknown,
}

/// The wire form of one binding. The machine interprets the form
/// against the class's transport; addresses here are class-relative
/// (channel-block offsets and vendor request numbers), never absolute
/// mixer addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireWrite {
    /// A UCX-class channel-register offset inside the channel block.
    UcxChannelWord { offset: u8 },
    /// A UCX-class vendor request outside the channel block.
    UcxVendor { request: u8 },
    /// A UCX-class matrix-cell write.
    UcxCell,
    /// A UC-class vendor request.
    UcVendor { request: u8 },
    /// A UC-class matrix write.
    UcMatrix,
    /// The UC output-channel level request; the master is kept in step.
    UcOutputLevel,
    /// A UC masked register write: read-modify-write of the request's
    /// register, writing the complete word back under `index` as mask.
    UcMaskedRegister { request: u8, index: u16 },
    /// The value is host-only; no device write exists.
    HostOnly,
    /// The class has no such field.
    Unsupported,
    /// The protocol path is not settled. Never guessed.
    Open,
}

/// How a scalar encodes into the binding's wire form. Closed set: a
/// field that fits no existing codec needs a new variant, a
/// specification entry, and capture evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// Encode a bool as the wire word 0 or 1.
    BoolWord,
    /// Encode an index scalar as an `InputLevel` code word. An index
    /// with no level mapping encodes as the +4 dBu code, mirroring the
    /// input level setter's fallback.
    LevelCodeWord,
    /// Encode an index scalar as a plain word. Range clamping and any
    /// per-index scaling are the field arm's mapping in the machine.
    IndexWord,
    /// Encode a dB number as a signed tenths-of-dB word.
    DbTenthsWord,
    /// One field of a whole-block write (input EQ): the scalar mutates
    /// one field of the block model, then the machine writes the whole
    /// channel-settings block, exactly as the granular setters do.
    EqFieldWord,
    /// One field of a whole-block write (input dynamics): the number
    /// scalar mutates one dynamics field, then the machine writes the
    /// whole dynamics block and models the clamped copy.
    DynamicsFieldWord,
    /// UC input phase: a bool scalar selects the normal/inverted
    /// (value, index-base) pair; the channel code rides in the index.
    PhaseWord,
    /// UC masked switch: a bool scalar sets or clears the field's bit
    /// in a read-modify-write of the mask register. Bit position is
    /// the field arm's mapping.
    MaskedBoolWord,
    /// UC reference level: an index scalar is written into the mask
    /// register at the binding's shift.
    RefCodeWord { shift: u8 },
}

/// The UCX-class atomic input bool bindings: one channel word per
/// field, exercised by the core writing machine. Offsets are the
/// channel-block offsets of `FIREFFACE-UCX-PROTOCOL-SPEC.md`.
pub static UCX_INPUT_BINDINGS: &[FieldBinding] = &[
    FieldBinding {
        family: Family::Input,
        field: FieldId::Phase,
        wire: WireWrite::UcxChannelWord { offset: 0x06 },
        codec: Codec::BoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::AutoSet,
        wire: WireWrite::UcxChannelWord { offset: 0x0a },
        codec: Codec::BoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Phantom,
        wire: WireWrite::UcxChannelWord { offset: 0x08 },
        codec: Codec::BoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::ReferenceLevel,
        wire: WireWrite::UcxChannelWord { offset: 0x08 },
        codec: Codec::LevelCodeWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::PreampGain,
        wire: WireWrite::UcxChannelWord { offset: 0x07 },
        codec: Codec::IndexWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::FxSend,
        wire: WireWrite::UcxChannelWord { offset: 0x01 },
        codec: Codec::DbTenthsWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::LowCutEnabled,
        wire: WireWrite::UcxChannelWord { offset: 0x20 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqEnabled,
        wire: WireWrite::UcxChannelWord { offset: 0x40 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::LowCutSlope,
        wire: WireWrite::UcxChannelWord { offset: 0x22 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::LowCutFreq,
        wire: WireWrite::UcxChannelWord { offset: 0x21 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand1Freq,
        wire: WireWrite::UcxChannelWord { offset: 0x42 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand1Q,
        wire: WireWrite::UcxChannelWord { offset: 0x43 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand1Gain,
        wire: WireWrite::UcxChannelWord { offset: 0x44 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand2Freq,
        wire: WireWrite::UcxChannelWord { offset: 0x45 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand2Q,
        wire: WireWrite::UcxChannelWord { offset: 0x46 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand2Gain,
        wire: WireWrite::UcxChannelWord { offset: 0x47 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand3Freq,
        wire: WireWrite::UcxChannelWord { offset: 0x49 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand3Q,
        wire: WireWrite::UcxChannelWord { offset: 0x4a },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand3Gain,
        wire: WireWrite::UcxChannelWord { offset: 0x4b },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand1Type,
        wire: WireWrite::UcxChannelWord { offset: 0x41 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::EqBand3Type,
        wire: WireWrite::UcxChannelWord { offset: 0x48 },
        codec: Codec::EqFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::AutoLevelEnabled,
        wire: WireWrite::UcxChannelWord { offset: 0x80 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::DynamicsEnabled,
        wire: WireWrite::UcxChannelWord { offset: 0x60 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::AutoMaxGain,
        wire: WireWrite::UcxChannelWord { offset: 0x81 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::AutoHeadroom,
        wire: WireWrite::UcxChannelWord { offset: 0x82 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::AutoRise,
        wire: WireWrite::UcxChannelWord { offset: 0x83 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::CompGain,
        wire: WireWrite::UcxChannelWord { offset: 0x61 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::CompAttack,
        wire: WireWrite::UcxChannelWord { offset: 0x62 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::CompRelease,
        wire: WireWrite::UcxChannelWord { offset: 0x63 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::CompThreshold,
        wire: WireWrite::UcxChannelWord { offset: 0x64 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::CompRatio,
        wire: WireWrite::UcxChannelWord { offset: 0x65 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::ExpThreshold,
        wire: WireWrite::UcxChannelWord { offset: 0x66 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::ExpRatio,
        wire: WireWrite::UcxChannelWord { offset: 0x67 },
        codec: Codec::DynamicsFieldWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Instrument,
        wire: WireWrite::UcxChannelWord { offset: 0x09 },
        codec: Codec::BoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Record,
        wire: WireWrite::UcxChannelWord { offset: 0x03 },
        codec: Codec::BoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UCX"],
        spec: "FIREFFACE-UCX-PROTOCOL-SPEC",
    },
];

/// The UCX-class binding for one input field, if the field is atomic.
pub fn ucx_input_binding(field: FieldId) -> Option<&'static FieldBinding> {
    UCX_INPUT_BINDINGS
        .iter()
        .find(|binding| binding.family == Family::Input && binding.field == field)
}

/// One field's wire rule for one protocol class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldBinding {
    pub family: Family,
    pub field: FieldId,
    pub wire: WireWrite,
    pub codec: Codec,
    pub readback: Readback,
    /// Marketing model names this row is verified for, for example
    /// `"Fireface UCX"`. A row without verification evidence is not
    /// added.
    pub verified_for: &'static [&'static str],
    /// The protocol specification section that owns this binding.
    pub spec: &'static str,
}

/// Which dim amount a send-dimming step applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimSource {
    /// The talkback dim for receiver outputs.
    Talkback,
    /// The listenback dim for the Main output.
    Listenback,
}

/// One step of a named write sequence. Closed set: a sequence that
/// needs a new primitive gains a variant here with specification
/// evidence, not a new code path in the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Begin capturing replaced words for a later restore.
    CaptureUndo,
    /// Dim every active send of the targeted outputs by the chosen
    /// dim amount, recording replaced words for undo.
    DimActiveSends {
        /// `true`: talkback receiver outputs. `false`: Main outputs.
        receivers: bool,
        dim: DimSource,
    },
    /// Route the talkback (or listenback) source into the targeted
    /// outputs at the measured split. Guard rules live in the machine.
    RouteSource {
        /// `true`: receivers with the talkback source. `false`: Main
        /// outputs with the listenback source.
        receivers: bool,
    },
    /// Mute the FX returns of receivers and Main, recording replaced
    /// words for undo.
    MuteFxReturns,
    /// Set bits in the monitor flags word, recording the replaced word.
    SetMonitorFlag(u16),
    /// Write the assembled burst and store the undo capture.
    SubmitBurst,
    /// Write the stored undo capture back verbatim.
    RestoreUndo,
    /// Cue engage: capture the target pair's FX returns, mute them,
    /// and store the cue state.
    CaptureFxMuteTarget,
    /// Cue engage: copy the source submix into the target pair.
    ApplyCueCopy,
    /// Cue engage: mark the cued output strip(s), clearing others.
    MarkCuedOutputs,
    /// Cue engage: write the cue monitor mask.
    WriteCueMask,
    /// Cue release: restore the target pair's sends from the model.
    RestorePairFromModel,
    /// Cue release: restore the captured FX return levels.
    RestoreFxReturns,
    /// Cue release: clear every output cue flag.
    ClearCueFlags,
    /// External Input engage, per monitor pair: zero every send, then
    /// insert the source pair. Interleaving is load-bearing because the
    /// insert addresses were just zeroed.
    ReplaceMonitorMixes,
    /// External Input engage: append FX-return mute writes for the
    /// captured monitor outputs.
    MuteFxReturnWrites,
    /// External Input engage: set the external flag, append the flags
    /// word, submit the burst and store the undo capture.
    SubmitExternalBurst,
    /// External Input release: restore every saved monitor pair from
    /// the model.
    RestoreMonitorPairs,
    /// External Input release: clear the external flag in settings and
    /// write the monitor flags word.
    ReleaseExternalFlags,
    /// Cue release: write the idle monitor mask.
    WriteIdleMask,
    /// Recall: move the Main Out pair to the recall level (through the
    /// dim saved levels when dimmed).
    RecallMainPair,
    /// Recall: follow the linked Speaker B by the same dB delta.
    RecallLinkedB,
    /// Assignment: release Mute FX when it is active.
    ReleaseMutefxIfActive,
    /// Assignment: release External Input when it is active.
    ReleaseExternalIfActive,
    /// Assignment: release Speaker B when it is active.
    ReleaseSpeakerBIfActive,
    /// Assignment: release Dim when it is active.
    ReleaseDimIfActive,
    /// Main B assignment: unmute the previous monitor pair.
    UnmuteOldMonitorPair,
    /// Assignment: store the Main Out assignment.
    StoreMainOutAssignment,
    /// Assignment: store the Main Out B assignment.
    StoreMainBAssignment,
    /// Main B assignment: clear Speaker B when unassigning.
    ClearSpeakerBIfNone,
    /// Main B assignment: write the Speaker B state word.
    WriteSpeakerBState,
    /// Assignment: write the monitor flags word.
    WriteMonitorFlags,
    /// Assignment: reconcile the control-room monitor invariant.
    ReconcileControlRoom,
    /// Mute FX engage: capture FX returns, mute them, mark active.
    CaptureAndMuteFxReturns,
    /// Mute FX release: clear the mute-FX flag in settings.
    ClearMutefx,
    /// Speaker B switch: release Mono from the old pair when active.
    ReleaseMonoIfActive,
    /// Speaker B switch: store the Speaker B flag.
    StoreSpeakerBFlag,
    /// Speaker B switch: reapply Mono when it was active.
    ReapplyMonoIfActive,
    /// Write both members' stereo words for a link transition.
    WriteStereoWords { family: Family },
    /// Store the link leaf in the settings model.
    StoreLinkLeaf { family: Family },
    /// Fold a pair's sources for the join.
    FoldPairSources { family: Family },
    /// Copy the even output's pair controls onto the odd member.
    CopyOutputPairControls,
    /// Write the pair volume and balance on both members (split also
    /// resets per-block balances first).
    SetOutputPairLevels,
    /// Copy the even input's saved strip onto the odd member.
    CopyInputStripToPartner,
    /// Mirror the even input strip over the odd member (join only).
    MirrorInputStrip,
    /// Refresh derived source pans after a link transition.
    RefreshSourcePans { family: Family },
    /// Write the UC full loopback bank (30 vendor writes).
    WriteLoopbackBank,
    /// Write the UC full matrix (all sources, reverse pair order).
    WriteFullMatrixUc,
    /// Dim engage: capture the monitor pairs' levels for restore.
    CaptureDimVolumes,
    /// Dim engage/adjust: write the saved levels scaled by the dim
    /// amount.
    ScaleSavedVolumes,
    /// Dim release: write the saved levels back.
    RestoreSavedVolumes,
    /// Write the UCX DIM global word.
    WriteDimWord(u16),
    /// Dim engage: mark dim active in settings.
    MarkDimOn,
    /// Dim release: clear dim state in settings.
    ClearDimState,
}

/// Identity of a named write sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SequenceId {
    TalkbackOn,
    TalkbackOff,
    CueOn,
    CueOff,
    ExternalOn,
    ExternalOff,
    LinkOn,
    LinkOff,
    InputLinkOn,
    InputLinkOff,
    FullMixerUc,
    DimOn,
    DimOff,
    DimAdjust,
    Recall,
    MainAssign,
    MainBAssign,
    MuteFxOn,
    MuteFxOff,
    SpeakerBSwitch,
}

/// One named write sequence for one protocol class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sequence {
    pub id: SequenceId,
    pub class: ProtocolClass,
    pub steps: &'static [Step],
}

/// The UCX/UFX-class talkback engage sequence: capture, dim receiver and Main
/// sends, route the talkback and listenback sources, mute FX returns,
/// set the monitor flag bit, submit one burst.
pub static UCXUFX_TALKBACK_ON: Sequence = Sequence {
    id: SequenceId::TalkbackOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::CaptureUndo,
        Step::DimActiveSends {
            receivers: true,
            dim: DimSource::Talkback,
        },
        Step::DimActiveSends {
            receivers: false,
            dim: DimSource::Listenback,
        },
        Step::RouteSource { receivers: true },
        Step::RouteSource { receivers: false },
        Step::MuteFxReturns,
        Step::SetMonitorFlag(0x0001),
        Step::SubmitBurst,
    ],
};

/// The UCX/UFX-class talkback release sequence: restore the captured words.
pub static UCXUFX_TALKBACK_OFF: Sequence = Sequence {
    id: SequenceId::TalkbackOff,
    class: ProtocolClass::UcxUfx,
    steps: &[Step::RestoreUndo],
};

/// The UCX/UFX-class cue engage sequence.
pub static UCXUFX_CUE_ON: Sequence = Sequence {
    id: SequenceId::CueOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::CaptureFxMuteTarget,
        Step::ApplyCueCopy,
        Step::MarkCuedOutputs,
        Step::WriteCueMask,
    ],
};

/// The UCX/UFX-class cue release sequence.
pub static UCXUFX_CUE_OFF: Sequence = Sequence {
    id: SequenceId::CueOff,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::RestorePairFromModel,
        Step::RestoreFxReturns,
        Step::ClearCueFlags,
        Step::WriteIdleMask,
    ],
};

/// The UCX/UFX-class External Input engage sequence.
pub static UCXUFX_EXTERNAL_ON: Sequence = Sequence {
    id: SequenceId::ExternalOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::ReplaceMonitorMixes,
        Step::MuteFxReturnWrites,
        Step::SubmitExternalBurst,
    ],
};

/// The UCX/UFX-class External Input release sequence.
pub static UCXUFX_EXTERNAL_OFF: Sequence = Sequence {
    id: SequenceId::ExternalOff,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::RestoreMonitorPairs,
        Step::RestoreFxReturns,
        Step::ReleaseExternalFlags,
    ],
};

/// The UCX/UFX-class output-pair join sequence.
pub static UCXUFX_LINK_ON: Sequence = Sequence {
    id: SequenceId::LinkOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::WriteStereoWords {
            family: Family::Output,
        },
        Step::StoreLinkLeaf {
            family: Family::Output,
        },
        Step::FoldPairSources {
            family: Family::Output,
        },
        Step::CopyOutputPairControls,
        Step::SetOutputPairLevels,
    ],
};

/// The UCX/UFX-class output-pair split sequence.
pub static UCXUFX_LINK_OFF: Sequence = Sequence {
    id: SequenceId::LinkOff,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::WriteStereoWords {
            family: Family::Output,
        },
        Step::StoreLinkLeaf {
            family: Family::Output,
        },
        Step::SetOutputPairLevels,
    ],
};

/// The UC full-mixer write sequence.
pub static UC_FULL_MIXER: Sequence = Sequence {
    id: SequenceId::FullMixerUc,
    class: ProtocolClass::Uc,
    steps: &[Step::WriteLoopbackBank, Step::WriteFullMatrixUc],
};

/// The UCX/UFX-class input-pair join sequence.
pub static UCXUFX_INPUT_LINK_ON: Sequence = Sequence {
    id: SequenceId::InputLinkOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::WriteStereoWords {
            family: Family::Input,
        },
        Step::StoreLinkLeaf {
            family: Family::Input,
        },
        Step::CopyInputStripToPartner,
        Step::MirrorInputStrip,
        Step::RefreshSourcePans {
            family: Family::Input,
        },
    ],
};

/// The UCX/UFX-class input-pair split sequence.
pub static UCXUFX_INPUT_LINK_OFF: Sequence = Sequence {
    id: SequenceId::InputLinkOff,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::WriteStereoWords {
            family: Family::Input,
        },
        Step::StoreLinkLeaf {
            family: Family::Input,
        },
        Step::RefreshSourcePans {
            family: Family::Input,
        },
    ],
};

/// The dim engage sequence.
pub static DIM_ON: Sequence = Sequence {
    id: SequenceId::DimOn,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::CaptureDimVolumes,
        Step::ScaleSavedVolumes,
        Step::WriteDimWord(1),
        Step::MarkDimOn,
    ],
};

/// The dim release sequence.
pub static DIM_OFF: Sequence = Sequence {
    id: SequenceId::DimOff,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::RestoreSavedVolumes,
        Step::WriteDimWord(0),
        Step::ClearDimState,
    ],
};

/// The dim amount-change sequence (dim already engaged).
pub static DIM_ADJUST: Sequence = Sequence {
    id: SequenceId::DimAdjust,
    class: ProtocolClass::UcxUfx,
    steps: &[Step::ScaleSavedVolumes],
};

/// The Main Out recall sequence. Speaker-B coupling suppression is
/// scoped by the wrapper, not a step, so it resets on error paths.
pub static RECALL: Sequence = Sequence {
    id: SequenceId::Recall,
    class: ProtocolClass::UcxUfx,
    steps: &[Step::RecallMainPair, Step::RecallLinkedB],
};

/// The UCX/UFX-class Main Out assignment sequence.
pub static UCXUFX_MAIN_ASSIGN: Sequence = Sequence {
    id: SequenceId::MainAssign,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::ReleaseMutefxIfActive,
        Step::ReleaseExternalIfActive,
        Step::ReleaseSpeakerBIfActive,
        Step::ReleaseDimIfActive,
        Step::StoreMainOutAssignment,
        Step::WriteMonitorFlags,
        Step::WriteSpeakerBState,
        Step::ReconcileControlRoom,
    ],
};

/// The UCX/UFX-class Main Out B assignment sequence.
pub static UCXUFX_MAINB_ASSIGN: Sequence = Sequence {
    id: SequenceId::MainBAssign,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::ReleaseMutefxIfActive,
        Step::ReleaseExternalIfActive,
        Step::ReleaseSpeakerBIfActive,
        Step::ReleaseDimIfActive,
        Step::UnmuteOldMonitorPair,
        Step::StoreMainBAssignment,
        Step::ClearSpeakerBIfNone,
        Step::WriteSpeakerBState,
        Step::ReconcileControlRoom,
    ],
};

/// The Mute FX engage sequence.
pub static MUTEFX_ON: Sequence = Sequence {
    id: SequenceId::MuteFxOn,
    class: ProtocolClass::UcxUfx,
    steps: &[Step::CaptureAndMuteFxReturns],
};

/// The Mute FX release sequence.
pub static MUTEFX_OFF: Sequence = Sequence {
    id: SequenceId::MuteFxOff,
    class: ProtocolClass::UcxUfx,
    steps: &[Step::RestoreFxReturns, Step::ClearMutefx],
};

/// The Speaker B switch sequence (engage or release by parameter).
pub static SPEAKER_B_SWITCH: Sequence = Sequence {
    id: SequenceId::SpeakerBSwitch,
    class: ProtocolClass::UcxUfx,
    steps: &[
        Step::ReleaseMonoIfActive,
        Step::StoreSpeakerBFlag,
        Step::ReconcileControlRoom,
        Step::WriteSpeakerBState,
        Step::ReapplyMonoIfActive,
    ],
};

/// The UC atomic input bindings. Masked-register rows are the `0x17`
/// levels word; the preamp row is the `0x1a` gain request.
pub static UC_INPUT_BINDINGS: &[FieldBinding] = &[
    FieldBinding {
        family: Family::Input,
        field: FieldId::Phase,
        wire: WireWrite::UcVendor { request: 0x18 },
        codec: Codec::PhaseWord,
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Phantom,
        wire: WireWrite::UcMaskedRegister {
            request: 0x17,
            index: 0xf03f,
        },
        codec: Codec::MaskedBoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Pad,
        wire: WireWrite::UcMaskedRegister {
            request: 0x17,
            index: 0xf03f,
        },
        codec: Codec::MaskedBoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::Instrument,
        wire: WireWrite::UcMaskedRegister {
            request: 0x17,
            index: 0xf03f,
        },
        codec: Codec::MaskedBoolWord,
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::ReferenceLevel,
        wire: WireWrite::UcMaskedRegister {
            request: 0x17,
            index: 0x0fc0,
        },
        codec: Codec::RefCodeWord { shift: 8 },
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
    FieldBinding {
        family: Family::Input,
        field: FieldId::PreampGain,
        wire: WireWrite::UcVendor { request: 0x1a },
        codec: Codec::IndexWord,
        readback: Readback::Device,
        verified_for: &["Fireface UC"],
        spec: "FIREFFACE-UC-PROTOCOL-SPEC",
    },
];

/// The UC binding for one input field, if the field is atomic.
pub fn uc_input_binding(field: FieldId) -> Option<&'static FieldBinding> {
    UC_INPUT_BINDINGS
        .iter()
        .find(|binding| binding.family == Family::Input && binding.field == field)
}
