//! The mixer-state vocabulary.
//!
//! This module adds the data-model types only. It does not change the served
//! state, the protocol mapping or the device writes. The existing state path
//! is migrated in later slices.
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
    FieldSpec {
        id: FieldId::CellLevel,
        name: "Cell level",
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
}
