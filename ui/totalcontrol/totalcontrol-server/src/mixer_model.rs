//! The mixer-state vocabulary.
//!
//! This module defines the data-model types. The projection fills them from
//! the device and the serializer serves their channel, cell and Main-display
//! values through the Remote map. Device writes remain on the action path.
//!
//! The definitions use a global field identity, a scoped address, a value
//! envelope, the output-fader and output-strip distinction, and the raw cell
//! flag word.

#![allow(dead_code)]

use std::collections::BTreeMap;

/// One channel address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    Input,
    Playback,
    Output,
}

/// A stable physical or logical port identity.
///
/// The port is not the transport mode, the sample rate or the wire index.
/// Those are configuration properties of the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortId(pub u16);

/// A channel identity that survives configuration changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChannelId {
    pub family: Family,
    pub port: PortId,
    pub lane: u16,
}

impl ChannelId {
    pub const fn new(family: Family, port: u16, lane: u16) -> Self {
        Self {
            family,
            port: PortId(port),
            lane,
        }
    }
}

/// The transport carried by a digital port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigitalTransport {
    Spdif,
    Adat,
    Aes,
    Madi,
}

/// The signal kind of a channel. The family is already in the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelKind {
    MicPreamp,
    Instrument,
    Line,
    Digital(DigitalTransport),
    Phones,
    Software,
}

/// One live-state address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Channel,
    Cell,
    Monitor,
    Setting,
}

/// A matrix source. The Main bus is a destination, not a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Channel(ChannelId),
}

/// A matrix destination. `Main` is destination row 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Destination {
    Main,
    Output(ChannelId),
}

/// A monitor path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathId {
    pub kind: MonitorPath,
    pub index: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MonitorPath {
    Main,
    MainB,
    Phones,
    Other,
}

/// The global semantic identity of one field.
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
}

/// One field address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Address {
    Channel {
        channel: ChannelId,
        field: FieldId,
    },
    Cell {
        source: Source,
        destination: Destination,
        field: FieldId,
    },
    Monitor {
        path: PathId,
        field: FieldId,
    },
    Setting {
        field: FieldId,
    },
}

impl Address {
    pub const fn scope(self) -> Scope {
        match self {
            Self::Channel { .. } => Scope::Channel,
            Self::Cell { .. } => Scope::Cell,
            Self::Monitor { .. } => Scope::Monitor,
            Self::Setting { .. } => Scope::Setting,
        }
    }

    pub const fn field(self) -> FieldId {
        match self {
            Self::Channel { field, .. }
            | Self::Cell { field, .. }
            | Self::Monitor { field, .. }
            | Self::Setting { field } => field,
        }
    }

    /// An address is valid only when the registry declares the field for its
    /// scope and, for a channel or cell, for its family.
    pub fn is_valid(self) -> bool {
        let Some(spec) = field(self.field()) else {
            return false;
        };
        if !spec.scopes.contains(&self.scope()) {
            return false;
        }
        match self {
            Self::Channel { channel, .. } => spec.families.contains(&channel.family),
            Self::Cell { source, .. } => match source {
                Source::Channel(channel) => spec.families.contains(&channel.family),
            },
            Self::Monitor { .. } | Self::Setting { .. } => true,
        }
    }
}

/// The raw cell flag word. Only bit 6 is decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellFlags(u32);

impl CellFlags {
    /// The only decoded flag: Solo.
    pub const SOLO: u32 = 0x40;

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn solo(self) -> bool {
        self.0 & Self::SOLO != 0
    }

    pub const fn with_solo(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::SOLO)
        } else {
            Self(self.0 & !Self::SOLO)
        }
    }
}

/// Who wins when two values disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    Device,
    Host,
    Derived,
    None,
}

/// The current relationship between the host value and the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sync {
    Unknown,
    Reported,
    InSync,
    Pending,
    Divergent,
    Unverifiable,
}

/// Whether a value is primary, a cache or transient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Primary,
    MirroredCache,
    Transient,
}

/// What captures or resets the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Persistence {
    Snapshot,
    Reset,
    Device,
    Never,
}

/// The outcome of the most recent write, as an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Pending,
    Acked,
    Confirmed,
    Rejected,
    TimedOut,
}

/// The four independent value axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueMeta {
    pub authority: Authority,
    pub sync: Sync,
    pub storage: Storage,
    pub persistence: Persistence,
}

impl Default for ValueMeta {
    fn default() -> Self {
        Self {
            authority: Authority::None,
            sync: Sync::Unknown,
            storage: Storage::Transient,
            persistence: Persistence::Never,
        }
    }
}

impl ValueMeta {
    pub const fn new(
        authority: Authority,
        sync: Sync,
        storage: Storage,
        persistence: Persistence,
    ) -> Self {
        Self {
            authority,
            sync,
            storage,
            persistence,
        }
    }

    /// Whether this combination is meaningful. Invalid combinations are a
    /// consistency-test failure, not a runtime fallback.
    pub const fn is_legal(self) -> bool {
        if matches!(self.authority, Authority::None) {
            return matches!(self.sync, Sync::Unknown)
                && matches!(self.storage, Storage::Transient)
                && matches!(self.persistence, Persistence::Never);
        }
        if matches!(self.sync, Sync::Pending) {
            return matches!(self.authority, Authority::Device | Authority::Host);
        }
        if matches!(self.authority, Authority::Derived) {
            return matches!(self.persistence, Persistence::Never);
        }
        true
    }
}

/// A field value. Bool, number, text and the raw cell flag word.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f32),
    Text(String),
    Flags(CellFlags),
}

impl Default for Value {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

/// A value and its state metadata.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldValue {
    pub value: Value,
    pub meta: ValueMeta,
}

/// A channel's live fields.
#[derive(Clone, Debug, Default)]
pub struct ChannelState {
    pub fields: BTreeMap<FieldId, FieldValue>,
}

/// One matrix cell.
#[derive(Clone, Debug, Default)]
pub struct CellState {
    pub level: FieldValue,
    pub pan: FieldValue,
    pub flags: FieldValue,
}

/// The monitor paths and the global monitor fields.
#[derive(Clone, Debug, Default)]
pub struct MonitorState {
    pub paths: BTreeMap<PathId, ChannelState>,
    pub global: ChannelState,
}

/// The live mixer state. The fader column is storage; the served fader is
/// the output channel's `OutputFaderLevel` field.
#[derive(Clone, Debug, Default)]
pub struct MixerState {
    pub channels: BTreeMap<ChannelId, ChannelState>,
    pub cells: BTreeMap<(Source, Destination), CellState>,
    pub monitor: MonitorState,
    pub settings: ChannelState,
}

/// The matrix shape of one device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatrixTopology {
    pub sources: usize,
    pub destinations: usize,
    pub main_destination: Destination,
    /// The host stores the served output fader in the matrix fader column.
    pub fader_column: bool,
}

/// The value kind of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Bool,
    Db,
    Pan,
    Enum,
    Integer,
    Number,
    Status,
    Label,
}

/// The physical unit of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Db,
    Linear,
    Hertz,
    Seconds,
    Milliseconds,
    Ratio,
    Code,
    None,
}

/// The semantic domain of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Level,
    Pan,
    Frequency,
    Time,
    Ratio,
    Code,
    Label,
}

/// A state-level coupling law, or identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coupling {
    Identity,
    Clamp,
}

/// The semantic role of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticRole {
    Config,
    Telemetry,
    Identity,
}

/// A hazard whose wrong value can cause harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hazard {
    None,
    Hearing,
    Physical,
    Safety,
}

/// One field-registry row.
#[derive(Clone, Copy, Debug)]
pub struct FieldSpec {
    pub id: FieldId,
    pub name: &'static str,
    pub kind: FieldKind,
    pub unit: Unit,
    pub domain: Domain,
    pub scopes: &'static [Scope],
    pub families: &'static [Family],
    pub coupling: Coupling,
    pub role: SemanticRole,
    pub hazard: Hazard,
}

impl FieldSpec {
    pub fn applies_to(&self, family: Family, scope: Scope) -> bool {
        self.scopes.contains(&scope) && self.families.contains(&family)
    }
}

const ALL_FAMILIES: &[Family] = &[Family::Input, Family::Playback, Family::Output];
const CELL_FAMILIES: &[Family] = &[Family::Input, Family::Playback];
const OUTPUT_FAMILY: &[Family] = &[Family::Output];
const INPUT_FAMILY: &[Family] = &[Family::Input];
const PLAYBACK_FAMILY: &[Family] = &[Family::Playback];
const INPUT_OUTPUT: &[Family] = &[Family::Input, Family::Output];
const PLAYBACK_OUTPUT: &[Family] = &[Family::Playback, Family::Output];
const INPUT_PLAYBACK: &[Family] = &[Family::Input, Family::Playback];

/// Channel fields the host serves as status or static records.
///
/// The mixer model does not own these values. The served state keeps its
/// seed/default status path for them. `NoTrim` is not in this list: the model
/// owns No Trim as host state for the Main-display scan, while the served
/// `0x0012` record still comes from the seed/status path.
pub const STATUS_FIELDS: &[FieldId] = &[
    FieldId::Status04,
    FieldId::Status06,
    FieldId::Status0b,
    FieldId::Status0d,
    FieldId::Status0e,
    FieldId::Status10,
    FieldId::Status14,
    FieldId::ChannelGain,
    FieldId::Loopback,
    FieldId::MirrorTo,
    FieldId::HideState,
    FieldId::LayoutOpenClose,
    FieldId::Reserved1,
];

/// The hazard class of one field.  A field outside the registry has no
/// hazard.
pub fn hazard(field: FieldId) -> Hazard {
    REGISTRY
        .iter()
        .find(|spec| spec.id == field)
        .map(|spec| spec.hazard)
        .unwrap_or(Hazard::None)
}

macro_rules! field {
    ($id:ident, $name:literal, $kind:ident, $unit:ident, $domain:ident, $scopes:expr, $families:expr, $coupling:ident, $role:ident, $hazard:ident) => {
        FieldSpec {
            id: FieldId::$id,
            name: $name,
            kind: FieldKind::$kind,
            unit: Unit::$unit,
            domain: Domain::$domain,
            scopes: $scopes,
            families: $families,
            coupling: Coupling::$coupling,
            role: SemanticRole::$role,
            hazard: Hazard::$hazard,
        }
    };
}

/// The seed registry. It defines the core vocabulary; the full 85-field
/// channel table is populated in the profile slice.
pub static REGISTRY: &[FieldSpec] = &[
    FieldSpec {
        id: FieldId::Label,
        name: "Label",
        kind: FieldKind::Label,
        unit: Unit::None,
        domain: Domain::Label,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Mute,
        name: "Mute",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Link,
        name: "Link",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::PreampGain,
        name: "Preamp gain",
        kind: FieldKind::Integer,
        unit: Unit::Code,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: INPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::Physical,
    },
    FieldSpec {
        id: FieldId::ChannelTrim,
        name: "Channel trim",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Phase,
        name: "Phase",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Width,
        name: "Width",
        kind: FieldKind::Pan,
        unit: Unit::Linear,
        domain: Domain::Pan,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Clamp,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::MsCoding,
        name: "M/S coding",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Pfl,
        name: "PFL",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::FxSend,
        name: "FX send",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: &[Family::Input, Family::Playback],
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::FxReturn,
        name: "FX return",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Record,
        name: "Record",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::EqEnabled,
        name: "EQ enabled",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: &[Family::Input, Family::Output],
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::DynamicsEnabled,
        name: "Dynamics enabled",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: &[Family::Input, Family::Output],
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    // The served cell leaf, not the physical DSP gain. The value includes the
    // link/split display offset the device stores on the leaf (for example the
    // +6.02 dB pair-sum offset of a linked source pair at a split destination).
    // The DSP gain behind the cell is not modelled.
    FieldSpec {
        id: FieldId::CellLevel,
        name: "Cell send level",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Cell],
        families: CELL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::CellPan,
        name: "Cell pan",
        kind: FieldKind::Pan,
        unit: Unit::Linear,
        domain: Domain::Pan,
        scopes: &[Scope::Cell],
        families: CELL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::CellFlags,
        name: "Cell flags",
        kind: FieldKind::Integer,
        unit: Unit::Code,
        domain: Domain::Code,
        scopes: &[Scope::Cell],
        families: CELL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::OutputFaderLevel,
        name: "Output fader level",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: OUTPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::Hearing,
    },
    FieldSpec {
        id: FieldId::OutputFaderBalance,
        name: "Output fader balance",
        kind: FieldKind::Pan,
        unit: Unit::Linear,
        domain: Domain::Pan,
        scopes: &[Scope::Channel],
        families: OUTPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::OutputFaderProperty,
        name: "Output fader property",
        kind: FieldKind::Integer,
        unit: Unit::Code,
        domain: Domain::Code,
        scopes: &[Scope::Channel],
        families: OUTPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::OutputStripLevel,
        name: "Output strip level",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Channel],
        families: OUTPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::Hearing,
    },
    FieldSpec {
        id: FieldId::OutputStripBalance,
        name: "Output strip balance",
        kind: FieldKind::Pan,
        unit: Unit::Linear,
        domain: Domain::Pan,
        scopes: &[Scope::Channel],
        families: OUTPUT_FAMILY,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::MonitorLevel,
        name: "Monitor level",
        kind: FieldKind::Db,
        unit: Unit::Db,
        domain: Domain::Level,
        scopes: &[Scope::Monitor],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::Hearing,
    },
    FieldSpec {
        id: FieldId::MonitorMute,
        name: "Monitor mute",
        kind: FieldKind::Bool,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Monitor],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    field!(DimEnabled, "Dim enabled", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(DimLevel, "Dim level", Db, Db, Level, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, Hearing),
    field!(RecallLevel, "Recall level", Db, Db, Level, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, Hearing),
    field!(TalkbackSource, "Talkback source", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(TalkbackDim, "Talkback dim", Db, Db, Level, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, Hearing),
    field!(ListenbackSource, "Listenback source", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(ListenbackDim, "Listenback dim", Db, Db, Level, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, Hearing),
    field!(ExternalInputEnabled, "External input enabled", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(ExternalInputSource, "External input source", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(ExternalInputGain, "External input gain", Db, Db, Level, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, Hearing),
    field!(MonitorAssignment, "Monitor assignment", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(SpeakerBLink, "Speaker B link", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(SpeakerB, "Speaker B", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(CueChannel, "Cue channel", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(CueTo, "Cue to", Integer, Code, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(MuteFx, "Mute FX", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(Mono, "Mono", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(PflMode, "PFL mode", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    field!(PflExclusive, "Exclusive PFL", Bool, None, Code, &[Scope::Monitor], ALL_FAMILIES, Identity, Config, None),
    FieldSpec {
        id: FieldId::SampleRate,
        name: "Sample rate",
        kind: FieldKind::Integer,
        unit: Unit::Hertz,
        domain: Domain::Frequency,
        scopes: &[Scope::Setting],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::ClockSource,
        name: "Clock source",
        kind: FieldKind::Enum,
        unit: Unit::None,
        domain: Domain::Code,
        scopes: &[Scope::Setting],
        families: ALL_FAMILIES,
        coupling: Coupling::Identity,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    FieldSpec {
        id: FieldId::Pitch,
        name: "Pitch",
        kind: FieldKind::Db,
        unit: Unit::Linear,
        domain: Domain::Ratio,
        scopes: &[Scope::Setting],
        families: ALL_FAMILIES,
        coupling: Coupling::Clamp,
        role: SemanticRole::Config,
        hazard: Hazard::None,
    },
    field!(ReferenceLevel, "Reference level", Integer, Code, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(Status04, "Status 0x0004", Status, Code, Code, &[Scope::Channel], PLAYBACK_FAMILY, Identity, Telemetry, None),
    field!(ChannelGain, "Channel gain", Status, Code, Code, &[Scope::Channel], PLAYBACK_OUTPUT, Identity, Telemetry, None),
    field!(Loopback, "Loopback", Status, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Telemetry, None),
    field!(Status06, "Status 0x0006", Status, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Telemetry, None),
    field!(Status0b, "Status 0x000b", Status, Code, Code, &[Scope::Channel], OUTPUT_FAMILY, Identity, Telemetry, None),
    field!(Status0d, "Status 0x000d", Status, Code, Code, &[Scope::Channel], PLAYBACK_OUTPUT, Identity, Telemetry, None),
    field!(Status0e, "Status 0x000e", Status, Code, Code, &[Scope::Channel], PLAYBACK_OUTPUT, Identity, Telemetry, None),
    field!(Status10, "Status 0x0010", Status, Code, Code, &[Scope::Channel], PLAYBACK_OUTPUT, Identity, Telemetry, None),
    field!(Status14, "Status 0x0014", Status, Code, Code, &[Scope::Channel], PLAYBACK_OUTPUT, Identity, Telemetry, None),
    // Model-owned host state used by the Main-display scan. The wire record
    // 0x0012 is still owned by the served seed/status path.
    field!(NoTrim, "No trim", Bool, None, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Config, None),
    field!(MirrorTo, "Mirror to", Status, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Telemetry, None),
    field!(AutoSet, "AutoSet", Bool, None, Code, &[Scope::Channel], INPUT_FAMILY, Identity, Config, None),
    field!(Phantom, "Phantom", Bool, None, Code, &[Scope::Channel], INPUT_FAMILY, Identity, Config, Physical),
    field!(Instrument, "Instrument", Bool, None, Code, &[Scope::Channel], INPUT_FAMILY, Identity, Config, None),
    field!(Pad, "PAD", Bool, None, Code, &[Scope::Channel], INPUT_FAMILY, Identity, Config, None),
    field!(TalkbackSelect, "Talkback select", Integer, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Config, None),
    field!(LowCutEnabled, "Low cut enable", Bool, None, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(LowCutSlope, "Low cut slope", Integer, Code, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(LowCutFreq, "Low cut frequency", Integer, Hertz, Frequency, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand1Freq, "EQ band 1 frequency", Integer, Hertz, Frequency, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand1Q, "EQ band 1 Q", Number, Ratio, Ratio, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand1Gain, "EQ band 1 gain", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand2Freq, "EQ band 2 frequency", Integer, Hertz, Frequency, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand2Q, "EQ band 2 Q", Number, Ratio, Ratio, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand2Gain, "EQ band 2 gain", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand3Freq, "EQ band 3 frequency", Integer, Hertz, Frequency, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand3Q, "EQ band 3 Q", Number, Ratio, Ratio, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand3Gain, "EQ band 3 gain", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand1Type, "EQ band 1 type", Enum, Code, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(EqBand3Type, "EQ band 3 type", Enum, Code, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(AutoLevelEnabled, "Auto level enable", Bool, None, Code, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(AutoMaxGain, "Auto level max gain", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(AutoHeadroom, "Auto level headroom", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(AutoRise, "Auto level rise time", Number, Seconds, Time, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(CompGain, "Compressor gain", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(CompAttack, "Compressor attack", Integer, Milliseconds, Time, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(CompRelease, "Compressor release", Integer, Milliseconds, Time, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(CompThreshold, "Compressor threshold", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(CompRatio, "Compressor ratio", Number, Ratio, Ratio, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(ExpThreshold, "Expander threshold", Db, Db, Level, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(ExpRatio, "Expander ratio", Number, Ratio, Ratio, &[Scope::Channel], INPUT_OUTPUT, Identity, Config, None),
    field!(HideState, "Hide state", Status, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Telemetry, None),
    field!(LayoutOpenClose, "Layout open/close", Status, Code, Code, &[Scope::Channel], INPUT_FAMILY, Identity, Telemetry, None),
    field!(Reserved1, "Layout mask", Status, Code, Code, &[Scope::Channel], ALL_FAMILIES, Identity, Telemetry, None),
];

/// Look up one global field.
pub fn field(id: FieldId) -> Option<&'static FieldSpec> {
    REGISTRY.iter().find(|spec| spec.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ucx_input(lane: u16) -> ChannelId {
        ChannelId::new(Family::Input, 1, lane)
    }

    fn ucx_output(lane: u16) -> ChannelId {
        ChannelId::new(Family::Output, 1, lane)
    }

    #[test]
    fn a_channel_identity_keeps_the_port_and_lane() {
        let adat = ChannelId::new(Family::Input, 3, 2);
        assert_eq!(adat.family, Family::Input);
        assert_eq!(adat.port, PortId(3));
        assert_eq!(adat.lane, 2);
        assert_ne!(adat, ChannelId::new(Family::Input, 3, 3));
    }

    #[test]
    fn cell_flags_preserve_unknown_bits() {
        let flags = CellFlags::from_bits(0x10040);
        assert!(flags.solo());
        assert_eq!(flags.bits(), 0x10040);
        assert_eq!(flags.with_solo(false).bits(), 0x10000);
        assert_eq!(flags.with_solo(true).bits(), 0x10040);
    }

    #[test]
    fn the_value_axes_reject_illegal_combinations() {
        assert!(ValueMeta::default().is_legal());
        assert!(!ValueMeta::new(
            Authority::None,
            Sync::Reported,
            Storage::Primary,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(!ValueMeta::new(
            Authority::Derived,
            Sync::Pending,
            Storage::MirroredCache,
            Persistence::Never
        )
        .is_legal());
        assert!(!ValueMeta::new(
            Authority::Derived,
            Sync::InSync,
            Storage::MirroredCache,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(ValueMeta::new(
            Authority::Host,
            Sync::Pending,
            Storage::Primary,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(ValueMeta::new(
            Authority::Device,
            Sync::Reported,
            Storage::Primary,
            Persistence::Reset
        )
        .is_legal());
    }

    #[test]
    fn the_address_reports_its_scope() {
        let channel = Address::Channel {
            channel: ucx_input(0),
            field: FieldId::Mute,
        };
        let cell = Address::Cell {
            source: Source::Channel(ucx_input(0)),
            destination: Destination::Output(ucx_output(2)),
            field: FieldId::CellLevel,
        };
        let monitor = Address::Monitor {
            path: PathId {
                kind: MonitorPath::Phones,
                index: 0,
            },
            field: FieldId::MonitorLevel,
        };
        let setting = Address::Setting {
            field: FieldId::SampleRate,
        };
        assert_eq!(channel.scope(), Scope::Channel);
        assert_eq!(cell.scope(), Scope::Cell);
        assert_eq!(monitor.scope(), Scope::Monitor);
        assert_eq!(setting.scope(), Scope::Setting);
        assert!(channel.is_valid());
        assert!(cell.is_valid());
        assert!(monitor.is_valid());
        assert!(setting.is_valid());
    }

    #[test]
    fn an_address_must_match_the_registry() {
        assert!(!Address::Cell {
            source: Source::Channel(ucx_input(0)),
            destination: Destination::Output(ucx_output(2)),
            field: FieldId::Mute,
        }
        .is_valid());

        assert!(!Address::Channel {
            channel: ucx_input(0),
            field: FieldId::OutputFaderLevel,
        }
        .is_valid());

        assert!(Address::Channel {
            channel: ucx_output(2),
            field: FieldId::OutputFaderLevel,
        }
        .is_valid());
    }

    #[test]
    fn the_core_registry_is_global_and_scoped() {
        let mute = field(FieldId::Mute).expect("mute");
        assert!(mute.applies_to(Family::Input, Scope::Channel));
        assert!(mute.applies_to(Family::Playback, Scope::Channel));
        assert!(mute.applies_to(Family::Output, Scope::Channel));
        assert!(!mute.applies_to(Family::Input, Scope::Cell));

        let gain = field(FieldId::PreampGain).expect("gain");
        assert_eq!(gain.families, INPUT_FAMILY);
        assert_eq!(gain.hazard, Hazard::Physical);

        let fader = field(FieldId::OutputFaderLevel).expect("fader");
        let strip = field(FieldId::OutputStripLevel).expect("strip");
        assert_eq!(fader.families, OUTPUT_FAMILY);
        assert_eq!(strip.families, OUTPUT_FAMILY);
        assert_ne!(fader.id, strip.id);
    }

    #[test]
    fn the_mixer_state_starts_empty() {
        let state = MixerState::default();
        assert!(state.channels.is_empty());
        assert!(state.cells.is_empty());
        assert!(state.monitor.paths.is_empty());
        assert!(state.settings.fields.is_empty());
    }

    fn sample_channel(family: Family) -> ChannelId {
        match family {
            Family::Input => ChannelId::new(Family::Input, 1, 0),
            Family::Playback => ChannelId::new(Family::Playback, 1, 0),
            Family::Output => ChannelId::new(Family::Output, 1, 0),
        }
    }

    /// The wire property -> semantic field map for the current UCX served set.
    /// This is a test map, not a registry field: the protocol code stays out
    /// of the field identity.
    fn channel_field(property: u16, family: Family) -> Option<FieldId> {
        use Family::*;
        Some(match (property, family) {
            (0x0000, _) => FieldId::Link,
            (0x0001, _) => FieldId::Label,
            (0x0002, _) => FieldId::Mute,
            (0x0003, _) => FieldId::FxReturn,
            (0x0004, Playback) => FieldId::Status04,
            (0x0004, Input | Output) => FieldId::ReferenceLevel,
            (0x0005, Input) => FieldId::PreampGain,
            (0x0005, Playback | Output) => FieldId::ChannelGain,
            (0x0006, _) => FieldId::Status06,
            (0x0007, _) => FieldId::Phase,
            (0x0008, _) => FieldId::MsCoding,
            (0x0009, _) => FieldId::Width,
            (0x000a, _) => FieldId::Pfl,
            (0x000b, Output) => FieldId::Status0b,
            (0x000b, Input | Playback) => FieldId::FxSend,
            (0x000c, _) => FieldId::Loopback,
            (0x000d, Input) => FieldId::Phantom,
            (0x000d, Playback | Output) => FieldId::Status0d,
            (0x000e, Input) => FieldId::Instrument,
            (0x000e, Playback | Output) => FieldId::Status0e,
            (0x000f, _) => FieldId::Record,
            (0x0010, Input) => FieldId::AutoSet,
            (0x0010, Playback | Output) => FieldId::Status10,
            (0x0011, _) => FieldId::TalkbackSelect,
            (0x0012, _) => FieldId::NoTrim,
            (0x0013, _) => FieldId::MirrorTo,
            (0x0014, Input) => FieldId::Pad,
            (0x0014, Playback | Output) => FieldId::Status14,
            (0x0015, Input | Output) => FieldId::LowCutEnabled,
            (0x0016, Input | Output) => FieldId::EqEnabled,
            (0x0017, Input | Output) => FieldId::LowCutSlope,
            (0x0018, Input | Output) => FieldId::LowCutFreq,
            (0x0019, Input | Output) => FieldId::EqBand1Freq,
            (0x001a, Input | Output) => FieldId::EqBand1Q,
            (0x001b, Input | Output) => FieldId::EqBand1Gain,
            (0x001c, Input | Output) => FieldId::EqBand2Freq,
            (0x001d, Input | Output) => FieldId::EqBand2Q,
            (0x001e, Input | Output) => FieldId::EqBand2Gain,
            (0x001f, Input | Output) => FieldId::EqBand3Freq,
            (0x0020, Input | Output) => FieldId::EqBand3Q,
            (0x0021, Input | Output) => FieldId::EqBand3Gain,
            (0x0022, Input | Output) => FieldId::EqBand1Type,
            (0x0023, Input | Output) => FieldId::EqBand3Type,
            (0x0024, Input | Output) => FieldId::AutoLevelEnabled,
            (0x0025, Input | Output) => FieldId::DynamicsEnabled,
            (0x0026, Input | Output) => FieldId::AutoMaxGain,
            (0x0027, Input | Output) => FieldId::AutoHeadroom,
            (0x0028, Input | Output) => FieldId::AutoRise,
            (0x0029, Input | Output) => FieldId::CompGain,
            (0x002a, Input | Output) => FieldId::CompAttack,
            (0x002b, Input | Output) => FieldId::CompRelease,
            (0x002c, Input | Output) => FieldId::CompThreshold,
            (0x002d, Input | Output) => FieldId::CompRatio,
            (0x002e, Input | Output) => FieldId::ExpThreshold,
            (0x002f, Input | Output) => FieldId::ExpRatio,
            (0x0030, _) => FieldId::HideState,
            (0x0032, Input) => FieldId::LayoutOpenClose,
            (0x0033, _) => FieldId::Reserved1,
            _ => return None,
        })
    }

    fn assert_channel_field(property: u16, family: Family) {
        let id = channel_field(property, family).unwrap_or_else(|| {
            panic!("no semantic field for property {property:#06x} in {family:?}")
        });
        let spec = field(id).unwrap_or_else(|| panic!("field {id:?} is not in the registry"));
        assert!(
            spec.families.contains(&family),
            "field {id:?} does not apply to {family:?}"
        );
        let address = Address::Channel {
            channel: sample_channel(family),
            field: id,
        };
        assert!(address.is_valid(), "invalid address for {id:?} in {family:?}");
    }

    #[test]
    fn the_ucx_served_channel_fields_are_in_the_registry() {
        for &property in crate::reset_defaults::INPUT_FIELDS {
            assert_channel_field(property, Family::Input);
        }
        for &property in crate::reset_defaults::PLAYBACK_FIELDS {
            assert_channel_field(property, Family::Playback);
        }
        for &property in crate::reset_defaults::OUTPUT_FIELDS {
            assert_channel_field(property, Family::Output);
        }
        for &property in crate::reset_defaults::HIDDEN_FIELDS {
            for family in [Family::Input, Family::Playback, Family::Output] {
                assert_channel_field(property, family);
            }
        }

        let host_only: &[(Family, &[u16])] = &[
            (
                Family::Input,
                &[0x0006, 0x000c, 0x0012, 0x0013, 0x0030, 0x0032],
            ),
            (
                Family::Playback,
                &[0x0006, 0x000c, 0x000d, 0x0012, 0x0013, 0x0014, 0x0030],
            ),
            (
                Family::Output,
                &[0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0030],
            ),
        ];
        for (family, properties) in host_only {
            for &property in *properties {
                assert_channel_field(property, *family);
            }
        }
    }
}
