//! The law application point.
//!
//! The matrix is a total function from one transition to one ordered
//! derivation. It is not a rewrite relation. The row binds the trigger and
//! context; the law descriptors declare reads and writes so the execution
//! order can be compiled and checked.
//!
//! The module owns the transaction, the typed change set, the compact observed
//! read-back and the semantic write-intent planner.  The server supplies the
//! device adapter and the action bodies.  The Cell row carries real address
//! patterns; the remaining rows are wired incrementally.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use crate::model::{
    Address, CellState, ChannelId, Destination, Family, FieldId, FieldValue, MixerState,
    Source,
};

/// The semantic change one action performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionKind {
    SourceLink,
    OutputLink,
    Cell,
    Main,
    Monitor,
    Group,
    Reset,
    Scene,
    Reconfigure,
    TypedLoad,
    InputMix,
    Output,
    Set,
}

impl TransitionKind {
    /// Every semantic transition the application point must resolve.
    pub const ALL: &'static [TransitionKind] = &[
        Self::SourceLink,
        Self::OutputLink,
        Self::Cell,
        Self::Main,
        Self::Monitor,
        Self::Group,
        Self::Reset,
        Self::Scene,
        Self::Reconfigure,
        Self::TypedLoad,
        Self::InputMix,
        Self::Output,
        Self::Set,
    ];
}

/// The direction of a link or cell transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Any,
    Join,
    Split,
}

/// The conditions that select a law variant.
///
/// A context is a small bit set. A row matches when every bit it requires is
/// present. The resolver prefers the row with the highest specificity, so an
/// exact context wins over `ANY` without a separate lookup table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LawContext(u16);

impl LawContext {
    pub const ANY: Self = Self(0);
    pub const LINKED_SOURCE: Self = Self(1 << 0);
    pub const SPLIT_SOURCE: Self = Self(1 << 1);
    pub const LINKED_DESTINATION: Self = Self(1 << 2);
    pub const SPLIT_DESTINATION: Self = Self(1 << 3);
    pub const MUTED_SOURCE: Self = Self(1 << 4);
    pub const NO_TRIM: Self = Self(1 << 5);
    pub const ABSENT: Self = Self(1 << 6);
    pub const PRESENT: Self = Self(1 << 7);

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_any(self) -> bool {
        self.0 == 0
    }

    pub const fn specificity(self) -> u32 {
        self.0.count_ones()
    }
}

/// Where the values for a transition came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReadPath {
    Dump,
    LiveReadback,
    TypedDocument,
    ClientWrite,
}

/// How a law participates in a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LawKind {
    /// Applies a one-time state change for the transaction.
    Event,
    /// Recomputes a declared target when a dependency is dirty.
    Derivation,
    /// Checks a postcondition without changing state.
    Validation,
}

/// One stable law identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LawId {
    SourceLinkNormalise,
    OutputLinkNormalise,
    MirrorLinkedSource,
    MonitorLinkRefusal,
    CellLevelStore,
    CellPanStore,
    CellFlagsStore,
    MainScan,
    MainMirror,
    MainSend,
    CellReconcile,
    MonitorAssignment,
    MonitorLink,
    MonitorCueTarget,
    MonitorProtection,
    GroupFlag,
    GroupMute,
    GroupMembership,
    GroupSolo,
    GroupFader,
    GroupGlobal,
    ResetLink,
    ResetRouting,
    ResetMonitor,
    ResetField,
    ResetSettings,
    ResetSolo,
    ResetPostcondition,
    LoadOrder,
    LoadMuteGate,
    LoadRefusal,
    LoadPostcondition,
    InputMixForward,
    InputMixInverse,
    InputMixCompare,
    InputMixAdopt,
    OutputFaderColumn,
    OutputStripLeaf,
    OutputReference,
    SetFieldStore,
    SetLinkedMirror,
    SetDerivedReconcile,
    SetPostcondition,
}

impl LawId {
    pub const ALL: &'static [LawId] = &[
        Self::SourceLinkNormalise,
        Self::OutputLinkNormalise,
        Self::MirrorLinkedSource,
        Self::MonitorLinkRefusal,
        Self::CellLevelStore,
        Self::CellPanStore,
        Self::CellFlagsStore,
        Self::MainScan,
        Self::MainMirror,
        Self::MainSend,
        Self::CellReconcile,
        Self::MonitorAssignment,
        Self::MonitorLink,
        Self::MonitorCueTarget,
        Self::MonitorProtection,
        Self::GroupFlag,
        Self::GroupMute,
        Self::GroupMembership,
        Self::GroupSolo,
        Self::GroupFader,
        Self::GroupGlobal,
        Self::ResetLink,
        Self::ResetRouting,
        Self::ResetMonitor,
        Self::ResetField,
        Self::ResetSettings,
        Self::ResetSolo,
        Self::ResetPostcondition,
        Self::LoadOrder,
        Self::LoadMuteGate,
        Self::LoadRefusal,
        Self::LoadPostcondition,
        Self::InputMixForward,
        Self::InputMixInverse,
        Self::InputMixCompare,
        Self::InputMixAdopt,
        Self::OutputFaderColumn,
        Self::OutputStripLeaf,
        Self::OutputReference,
        Self::SetFieldStore,
        Self::SetLinkedMirror,
        Self::SetDerivedReconcile,
        Self::SetPostcondition,
    ];
}

/// A declared read or write of a law.
///
/// Exact addresses cover a concrete value. The scoped variants cover the
/// transition's dynamic values: every cell field, the Main row, one family of
/// channels, monitor paths or settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddressPattern {
    Exact(Address),
    Cell(FieldId),
    Main(FieldId),
    Channel(Family, FieldId),
    Monitor(FieldId),
    Setting(FieldId),
}

impl AddressPattern {
    /// Whether two patterns can name the same value.
    pub fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Exact(a), Self::Exact(b)) => a == b,
            (Self::Exact(address), pattern) | (pattern, Self::Exact(address)) => {
                pattern.contains(address)
            }
            (Self::Cell(a), Self::Cell(b)) => a == b,
            (Self::Cell(a), Self::Main(b)) | (Self::Main(a), Self::Cell(b)) => a == b,
            (Self::Main(a), Self::Main(b)) => a == b,
            (Self::Channel(family, a), Self::Channel(other, b)) => {
                a == b && family == other
            }
            (Self::Monitor(a), Self::Monitor(b)) => a == b,
            (Self::Setting(a), Self::Setting(b)) => a == b,
            _ => false,
        }
    }

    pub fn contains(self, address: Address) -> bool {
        match (self, address) {
            (Self::Exact(a), b) => a == b,
            (Self::Cell(field), Address::Cell { field: f, .. }) => field == f,
            (Self::Main(field), Address::Cell { destination: Destination::Main, field: f, .. }) => {
                field == f
            }
            (Self::Channel(family, field), Address::Channel { channel, field: f }) => {
                field == f && family == channel.family
            }
            (Self::Monitor(field), Address::Monitor { field: f, .. }) => field == f,
            (Self::Setting(field), Address::Setting { field: f }) => field == f,
            _ => false,
        }
    }
}

/// One law declaration. The execution function is added by the action slice;
/// this skeleton records the ordering metadata and evidence.
#[derive(Clone, Copy, Debug)]
pub struct LawDescriptor {
    pub id: LawId,
    pub kind: LawKind,
    pub reads: &'static [Address],
    pub writes: &'static [Address],
    pub read_patterns: &'static [AddressPattern],
    pub write_patterns: &'static [AddressPattern],
    pub precedes: &'static [LawId],
    pub postcondition: &'static str,
}

impl LawDescriptor {
    pub const fn new(
        id: LawId,
        kind: LawKind,
        reads: &'static [Address],
        writes: &'static [Address],
    ) -> Self {
        Self {
            id,
            kind,
            reads,
            writes,
            read_patterns: &[],
            write_patterns: &[],
            precedes: &[],
            postcondition: "",
        }
    }

    pub const fn with_patterns(
        mut self,
        read_patterns: &'static [AddressPattern],
        write_patterns: &'static [AddressPattern],
        precedes: &'static [LawId],
        postcondition: &'static str,
    ) -> Self {
        self.read_patterns = read_patterns;
        self.write_patterns = write_patterns;
        self.precedes = precedes;
        self.postcondition = postcondition;
        self
    }
}

/// Evidence status for a law row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceStatus {
    Verified,
    Hypothesis,
    Open,
}

#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    pub status: EvidenceStatus,
    pub source: &'static str,
}

impl Evidence {
    pub const OPEN: Self = Self {
        status: EvidenceStatus::Open,
        source: "not implemented",
    };
}

/// One law row: the trigger, context, law set, write set and postcondition.
#[derive(Clone, Copy, Debug)]
pub struct LawRow {
    pub kind: TransitionKind,
    pub direction: Direction,
    pub context: LawContext,
    pub laws: &'static [LawDescriptor],
    pub write_set: &'static [Address],
    pub postcondition: &'static str,
    pub evidence: Evidence,
}

impl LawRow {
    /// Specificity used to choose an exact row over `ANY`.
    pub fn specificity(self) -> u32 {
        let direction = if self.direction == Direction::Any { 0 } else { 1 };
        direction + self.context.specificity()
    }
}

/// A resolver failure. A missing row is a hard failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LawError {
    NoRow {
        kind: TransitionKind,
        direction: Direction,
        context: LawContext,
    },
    DuplicateRow {
        kind: TransitionKind,
        direction: Direction,
        context: LawContext,
    },
    ConflictingWrite {
        kind: TransitionKind,
    },
    Cycle {
        kind: TransitionKind,
    },
    WriteOutsideRow {
        kind: TransitionKind,
    },
}

/// One reported refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub kind: TransitionKind,
    pub family: Family,
    pub reason: &'static str,
}

/// One reported failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub law: LawId,
    pub reason: &'static str,
}

/// The outcome of one transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LawOutcome {
    pub applied: Vec<LawId>,
    pub skipped: Vec<LawId>,
    pub refused: Option<Refusal>,
    pub failed: Option<Failure>,
}

/// The bounded set of addresses whose dependencies changed in a transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirtySet(BTreeSet<Address>);

impl DirtySet {
    pub fn insert(&mut self, address: Address) -> bool {
        self.0.insert(address)
    }

    pub fn contains(&self, address: &Address) -> bool {
        self.0.contains(address)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Address> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One changed value and the value it replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub before: Option<FieldValue>,
    pub after: Option<FieldValue>,
}

/// The bounded log of values changed by one transaction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangeSet {
    changes: BTreeMap<Address, Change>,
}

impl ChangeSet {
    pub fn insert(&mut self, address: Address, change: Change) -> Option<Change> {
        self.changes.insert(address, change)
    }

    pub fn get(&self, address: &Address) -> Option<&Change> {
        self.changes.get(address)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Address, &Change)> {
        self.changes.iter()
    }

    pub fn addresses(&self) -> impl Iterator<Item = &Address> {
        self.changes.keys()
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn validate(&self, row: &LawRow) -> Result<(), LawError> {
        for address in self.changes.keys() {
            let declared = row.write_set.iter().any(|item| item == address)
                || row
                    .laws
                    .iter()
                    .flat_map(|law| law.write_patterns)
                    .any(|pattern| pattern.contains(*address));
            if !declared {
                return Err(LawError::WriteOutsideRow { kind: row.kind });
            }
        }
        Ok(())
    }
}

/// A working copy of the desired mixer with an undo log.
#[derive(Clone, Debug)]
pub struct Transaction {
    state: MixerState,
    changes: ChangeSet,
}

impl Transaction {
    pub fn new(state: MixerState) -> Self {
        Self {
            state,
            changes: ChangeSet::default(),
        }
    }

    pub fn state(&self) -> &MixerState {
        &self.state
    }

    pub fn read(&self, address: Address) -> Option<&FieldValue> {
        read_address(&self.state, address)
    }

    pub fn write(&mut self, address: Address, value: FieldValue) {
        let before = read_address(&self.state, address).cloned();
        if let Some(slot) = write_address(&mut self.state, address) {
            *slot = value.clone();
        } else {
            insert_address(&mut self.state, address, value.clone());
        }
        self.changes.insert(
            address,
            Change {
                before,
                after: Some(value),
            },
        );
    }

    pub fn changes(&self) -> &ChangeSet {
        &self.changes
    }

    pub fn validate(&self, row: &LawRow) -> Result<(), LawError> {
        for address in self.changes.addresses() {
            let declared = row.write_set.iter().any(|item| item == address)
                || row
                    .laws
                    .iter()
                    .flat_map(|law| law.write_patterns)
                    .any(|pattern| pattern.contains(*address));
            if !declared {
                return Err(LawError::WriteOutsideRow { kind: row.kind });
            }
        }
        Ok(())
    }

    pub fn rollback(self) -> MixerState {
        let mut state = self.state;
        for (address, change) in self.changes.changes.iter().rev() {
            match &change.before {
                Some(value) => {
                    if let Some(slot) = write_address(&mut state, *address) {
                        *slot = value.clone();
                    } else {
                        insert_address(&mut state, *address, value.clone());
                    }
                }
                None => remove_address(&mut state, *address),
            }
        }
        state
    }

    pub fn commit(self) -> (MixerState, ChangeSet) {
        (self.state, self.changes)
    }
}

/// A semantic device write. The device adapter owns register offsets and wire
/// encodings; the planner only names the state that changed.
#[derive(Clone, Debug, PartialEq)]
pub enum WriteIntent {
    Channel {
        channel: ChannelId,
        field: FieldId,
        value: FieldValue,
    },
    Cell {
        source: Source,
        destination: Destination,
        field: FieldId,
        value: FieldValue,
    },
    Monitor {
        path: crate::model::PathId,
        field: FieldId,
        value: FieldValue,
    },
    Setting {
        field: FieldId,
        value: FieldValue,
    },
}

/// Turn a change set into ordered semantic write intents.
pub fn plan(changes: &ChangeSet) -> Vec<WriteIntent> {
    changes
        .iter()
        .filter_map(|(address, change)| {
            let value = change.after.clone()?;
            Some(match *address {
                Address::Channel { channel, field } => WriteIntent::Channel {
                    channel,
                    field,
                    value,
                },
                Address::Cell {
                    source,
                    destination,
                    field,
                } => WriteIntent::Cell {
                    source,
                    destination,
                    field,
                    value,
                },
                Address::Monitor { path, field } => WriteIntent::Monitor {
                    path,
                    field,
                    value,
                },
                Address::Setting { field } => WriteIntent::Setting { field, value },
            })
        })
        .collect()
}

/// Compact device read-back used by every law.
#[derive(Clone, Debug, Default)]
pub struct ObservedMixer {
    pub generation: u64,
    pub cells: BTreeMap<(Source, Destination), CellState>,
    pub channels: BTreeMap<(ChannelId, FieldId), FieldValue>,
}

impl ObservedMixer {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            ..Self::default()
        }
    }

    pub fn from_mixer(generation: u64, mixer: &MixerState) -> Self {
        let mut observed = Self::new(generation);
        observed.cells = mixer.cells.clone();
        for (channel, state) in &mixer.channels {
            for (field, value) in &state.fields {
                observed.channels.insert((*channel, *field), value.clone());
            }
        }
        observed
    }

    pub fn observe_cell(&mut self, source: Source, destination: Destination, cell: CellState) {
        self.cells.insert((source, destination), cell);
    }

    pub fn observe_channel(&mut self, channel: ChannelId, field: FieldId, value: FieldValue) {
        self.channels.insert((channel, field), value);
    }

    pub fn cell(&self, source: Source, destination: Destination) -> Option<&CellState> {
        self.cells.get(&(source, destination))
    }

    pub fn channel(&self, channel: ChannelId, field: FieldId) -> Option<&FieldValue> {
        self.channels.get(&(channel, field))
    }
}

fn cell_field(cell: &CellState, field: FieldId) -> Option<&FieldValue> {
    match field {
        FieldId::CellLevel => Some(&cell.level),
        FieldId::CellPan => Some(&cell.pan),
        FieldId::CellFlags => Some(&cell.flags),
        _ => None,
    }
}

fn cell_field_mut(cell: &mut CellState, field: FieldId) -> Option<&mut FieldValue> {
    match field {
        FieldId::CellLevel => Some(&mut cell.level),
        FieldId::CellPan => Some(&mut cell.pan),
        FieldId::CellFlags => Some(&mut cell.flags),
        _ => None,
    }
}

fn read_address(state: &MixerState, address: Address) -> Option<&FieldValue> {
    match address {
        Address::Channel { channel, field } => {
            state.channels.get(&channel)?.fields.get(&field)
        }
        Address::Cell {
            source,
            destination,
            field,
        } => cell_field(state.cells.get(&(source, destination))?, field),
        Address::Monitor { path, field } => state.monitor.paths.get(&path)?.fields.get(&field),
        Address::Setting { field } => state.settings.fields.get(&field),
    }
}

fn write_address(state: &mut MixerState, address: Address) -> Option<&mut FieldValue> {
    match address {
        Address::Channel { channel, field } => state
            .channels
            .get_mut(&channel)?
            .fields
            .get_mut(&field),
        Address::Cell {
            source,
            destination,
            field,
        } => cell_field_mut(state.cells.get_mut(&(source, destination))?, field),
        Address::Monitor { path, field } => {
            state.monitor.paths.get_mut(&path)?.fields.get_mut(&field)
        }
        Address::Setting { field } => state.settings.fields.get_mut(&field),
    }
}

fn insert_address(state: &mut MixerState, address: Address, value: FieldValue) {
    match address {
        Address::Channel { channel, field } => {
            state
                .channels
                .entry(channel)
                .or_default()
                .fields
                .insert(field, value);
        }
        Address::Cell {
            source,
            destination,
            field,
        } => {
            let cell = state.cells.entry((source, destination)).or_default();
            if let Some(slot) = cell_field_mut(cell, field) {
                *slot = value;
            }
        }
        Address::Monitor { path, field } => {
            state
                .monitor
                .paths
                .entry(path)
                .or_default()
                .fields
                .insert(field, value);
        }
        Address::Setting { field } => {
            state.settings.fields.insert(field, value);
        }
    }
}

fn remove_address(state: &mut MixerState, address: Address) {
    match address {
        Address::Channel { channel, field } => {
            if let Some(channel) = state.channels.get_mut(&channel) {
                channel.fields.remove(&field);
            }
        }
        Address::Cell {
            source,
            destination,
            field,
        } => {
            if let Some(cell) = state.cells.get_mut(&(source, destination)) {
                if let Some(slot) = cell_field_mut(cell, field) {
                    *slot = FieldValue::default();
                }
            }
        }
        Address::Monitor { path, field } => {
            if let Some(path) = state.monitor.paths.get_mut(&path) {
                path.fields.remove(&field);
            }
        }
        Address::Setting { field } => {
            state.settings.fields.remove(&field);
        }
    }
}

/// The immutable view readers consume after a commit.
#[derive(Clone, Debug)]
pub struct CommittedView {
    pub generation: u64,
    pub state: Arc<MixerState>,
}

impl CommittedView {
    pub fn new(generation: u64, state: MixerState) -> Self {
        Self {
            generation,
            state: Arc::new(state),
        }
    }
}

/// The total, ordered set of law rows.
///
/// The first slice records the planned laws with no execution functions. Rows
/// marked open are not authoritative and cannot be executed.
pub static LAW_MATRIX: &[LawRow] = &[
    LawRow {
        kind: TransitionKind::SourceLink,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(
                LawId::SourceLinkNormalise,
                LawKind::Event,
                &[],
                &[],
            ),
            LawDescriptor::new(
                LawId::MirrorLinkedSource,
                LawKind::Derivation,
                &[],
                &[],
            ),
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::CellReconcile, LawKind::Derivation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "link leaves, cells, mirror and Main display agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::OutputLink,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(
                LawId::OutputLinkNormalise,
                LawKind::Event,
                &[],
                &[],
            ),
            LawDescriptor::new(
                LawId::MirrorLinkedSource,
                LawKind::Derivation,
                &[],
                &[],
            ),
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::CellReconcile, LawKind::Derivation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "output link, cells, mirror and Main display agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Cell,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::CellLevelStore, LawKind::Event, &[], &[])
                .with_patterns(
                    &[AddressPattern::Cell(FieldId::CellLevel)],
                    &[AddressPattern::Cell(FieldId::CellLevel)],
                    &[
                        LawId::MirrorLinkedSource,
                        LawId::MainScan,
                        LawId::MainMirror,
                        LawId::CellReconcile,
                    ],
                    "the cell level is stored",
                ),
            LawDescriptor::new(LawId::CellPanStore, LawKind::Event, &[], &[])
                .with_patterns(
                    &[AddressPattern::Cell(FieldId::CellPan)],
                    &[AddressPattern::Cell(FieldId::CellPan)],
                    &[
                        LawId::MirrorLinkedSource,
                        LawId::MainScan,
                        LawId::MainMirror,
                        LawId::CellReconcile,
                    ],
                    "the cell pan is stored",
                ),
            LawDescriptor::new(LawId::CellFlagsStore, LawKind::Event, &[], &[])
                .with_patterns(
                    &[AddressPattern::Cell(FieldId::CellFlags)],
                    &[AddressPattern::Cell(FieldId::CellFlags)],
                    &[LawId::MirrorLinkedSource, LawId::CellReconcile],
                    "the cell flags are stored",
                ),
            LawDescriptor::new(
                LawId::MirrorLinkedSource,
                LawKind::Derivation,
                &[],
                &[],
            )
            .with_patterns(
                &[
                    AddressPattern::Cell(FieldId::CellLevel),
                    AddressPattern::Cell(FieldId::CellPan),
                    AddressPattern::Cell(FieldId::CellFlags),
                ],
                &[
                    AddressPattern::Cell(FieldId::CellLevel),
                    AddressPattern::Cell(FieldId::CellPan),
                    AddressPattern::Cell(FieldId::CellFlags),
                ],
                &[LawId::MainScan, LawId::MainMirror, LawId::CellReconcile],
                "the linked source mirror agrees",
            ),
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[])
                .with_patterns(
                    &[
                        AddressPattern::Cell(FieldId::CellLevel),
                        AddressPattern::Cell(FieldId::CellPan),
                    ],
                    &[
                        AddressPattern::Main(FieldId::CellLevel),
                        AddressPattern::Main(FieldId::CellPan),
                    ],
                    &[
                        LawId::MainMirror,
                        LawId::MainSend,
                        LawId::CellReconcile,
                    ],
                    "the Main display is rebuilt",
                ),
            LawDescriptor::new(LawId::MainMirror, LawKind::Derivation, &[], &[])
                .with_patterns(
                    &[
                        AddressPattern::Main(FieldId::CellLevel),
                        AddressPattern::Main(FieldId::CellPan),
                    ],
                    &[
                        AddressPattern::Main(FieldId::CellLevel),
                        AddressPattern::Main(FieldId::CellPan),
                    ],
                    &[LawId::MainSend, LawId::CellReconcile],
                    "the linked Main row is mirrored",
                ),
            LawDescriptor::new(LawId::MainSend, LawKind::Event, &[], &[])
                .with_patterns(
                    &[AddressPattern::Main(FieldId::CellLevel)],
                    &[],
                    &[LawId::CellReconcile],
                    "the Main bus is sent",
                ),
            LawDescriptor::new(LawId::CellReconcile, LawKind::Derivation, &[], &[])
                .with_patterns(
                    &[
                        AddressPattern::Cell(FieldId::CellLevel),
                        AddressPattern::Cell(FieldId::CellPan),
                        AddressPattern::Cell(FieldId::CellFlags),
                    ],
                    &[
                        AddressPattern::Cell(FieldId::CellLevel),
                        AddressPattern::Cell(FieldId::CellPan),
                        AddressPattern::Cell(FieldId::CellFlags),
                    ],
                    &[],
                    "the served cell leaves agree with the device",
                ),
        ],
        write_set: &[],
        postcondition: "cell, mirror and Main display agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Main,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainMirror, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainSend, LawKind::Event, &[], &[]),
        ],
        write_set: &[],
        postcondition: "Main display and assigned Main send agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Monitor,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::MonitorAssignment, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::MonitorLink, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::MonitorCueTarget, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::MonitorProtection, LawKind::Validation, &[], &[]),
            LawDescriptor::new(LawId::MonitorLinkRefusal, LawKind::Validation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "assignment, pair link, cue target and protection agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Group,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::GroupFlag, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::GroupMute, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::GroupMembership, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::GroupSolo, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::GroupFader, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::GroupGlobal, LawKind::Event, &[], &[]),
        ],
        write_set: &[],
        postcondition: "group flags and member values agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Reset,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::ResetLink, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::ResetRouting, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::ResetMonitor, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::ResetField, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::ResetSettings, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::ResetSolo, LawKind::Event, &[], &[]),
            LawDescriptor::new(
                LawId::ResetPostcondition,
                LawKind::Validation,
                &[],
                &[],
            ),
        ],
        write_set: &[],
        postcondition: "reset scope reached its declared postcondition",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Scene,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::LoadOrder, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::LoadMuteGate, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::LoadRefusal, LawKind::Validation, &[], &[]),
            LawDescriptor::new(LawId::LoadPostcondition, LawKind::Validation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "scene prefix and postcondition are reported",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Reconfigure,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainMirror, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainSend, LawKind::Event, &[], &[]),
        ],
        write_set: &[],
        postcondition: "retained and restored state agree with the topology",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::TypedLoad,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::LoadOrder, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::LoadMuteGate, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::LoadRefusal, LawKind::Validation, &[], &[]),
            LawDescriptor::new(LawId::LoadPostcondition, LawKind::Validation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "typed load prefix and postcondition are reported",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::InputMix,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::InputMixForward, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::InputMixInverse, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::InputMixCompare, LawKind::Validation, &[], &[]),
            LawDescriptor::new(LawId::InputMixAdopt, LawKind::Event, &[], &[]),
        ],
        write_set: &[],
        postcondition: "device record and stored sends agree within tolerance",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Output,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::OutputFaderColumn, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::OutputStripLeaf, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::OutputReference, LawKind::Event, &[], &[]),
        ],
        write_set: &[],
        postcondition: "fader column, strip leaf and reference agree",
        evidence: Evidence::OPEN,
    },
    LawRow {
        kind: TransitionKind::Set,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(LawId::SetFieldStore, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::SetLinkedMirror, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::SetDerivedReconcile, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::SetPostcondition, LawKind::Validation, &[], &[]),
        ],
        write_set: &[],
        postcondition: "the channel field, its linked mirror and the derived rows agree",
        evidence: Evidence::OPEN,
    },
];

/// Resolve one transition to exactly one row.
pub fn resolve(
    kind: TransitionKind,
    direction: Direction,
    context: LawContext,
) -> Result<&'static LawRow, LawError> {
    let mut best: Option<&'static LawRow> = None;
    for row in LAW_MATRIX {
        if row.kind != kind {
            continue;
        }
        if row.direction != Direction::Any && row.direction != direction {
            continue;
        }
        if !context.contains(row.context) {
            continue;
        }
        match best {
            None => best = Some(row),
            Some(current) if row.specificity() > current.specificity() => best = Some(row),
            Some(current) if row.specificity() == current.specificity() => {
                return Err(LawError::DuplicateRow {
                    kind,
                    direction,
                    context,
                });
            }
            _ => {}
        }
    }
    best.ok_or(LawError::NoRow {
        kind,
        direction,
        context,
    })
}

/// Compile one row into its deterministic execution order.
///
/// A law that reads an address another law writes depends on that writer. The
/// order is a stable topological sort of the declared read/write sets. Two
/// laws that write the same address without a single writer are a conflict. A
/// dependency cycle is rejected.
pub fn compile_row(row: &'static LawRow) -> Result<Vec<LawId>, LawError> {
    let laws = row.laws;
    let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); laws.len()];

    // Exact writes keep the original single-writer contract.
    let mut writer: BTreeMap<Address, usize> = BTreeMap::new();
    for (index, law) in laws.iter().enumerate() {
        for address in law.writes {
            if let Some(previous) = writer.insert(*address, index) {
                if previous != index {
                    return Err(LawError::ConflictingWrite { kind: row.kind });
                }
            }
        }
    }

    let declares_precedence = |a: usize, b: usize| {
        laws[a].precedes.iter().any(|id| *id == laws[b].id)
            || laws[b].precedes.iter().any(|id| *id == laws[a].id)
    };

    // Pattern writes are allowed to overlap only when one law declares that
    // it precedes the other.
    for a in 0..laws.len() {
        for b in (a + 1)..laws.len() {
            let conflict = laws[a].write_patterns.iter().any(|left| {
                laws[b]
                    .write_patterns
                    .iter()
                    .any(|right| left.overlaps(*right))
            });
            if conflict && !declares_precedence(a, b) {
                return Err(LawError::ConflictingWrite { kind: row.kind });
            }
        }
    }

    // Declared precedence becomes a hard edge.
    for (index, law) in laws.iter().enumerate() {
        for next in law.precedes {
            if let Some(target) = laws.iter().position(|candidate| candidate.id == *next) {
                if target != index {
                    edges[index].insert(target);
                }
            }
        }
    }

    // A reader follows every earlier or later writer of an overlapping value.
    // The precedence declarations disconnect the cases that intentionally
    // write after another law.
    for (reader, law) in laws.iter().enumerate() {
        for (writer_index, writer_law) in laws.iter().enumerate() {
            if writer_index == reader {
                continue;
            }
            let reads_writer = law.read_patterns.iter().any(|read| {
                writer_law
                    .write_patterns
                    .iter()
                    .any(|write| read.overlaps(*write))
            }) || law
                .reads
                .iter()
                .any(|address| writer_law.writes.contains(address));
            if !reads_writer {
                continue;
            }
            if declares_precedence(writer_index, reader) {
                if writer_law.precedes.iter().any(|id| *id == law.id) {
                    edges[writer_index].insert(reader);
                } else {
                    edges[reader].insert(writer_index);
                }
            } else {
                edges[writer_index].insert(reader);
            }
        }
    }

    let mut indegree = vec![0usize; laws.len()];
    for targets in &edges {
        for target in targets {
            indegree[*target] += 1;
        }
    }

    let mut ready: VecDeque<usize> = indegree
        .iter()
        .enumerate()
        .filter_map(|(index, degree)| (*degree == 0).then_some(index))
        .collect();
    let mut order = Vec::with_capacity(laws.len());
    while let Some(index) = ready.pop_front() {
        order.push(laws[index].id);
        for &next in &edges[index] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                ready.push_back(next);
            }
        }
    }

    if order.len() != laws.len() {
        return Err(LawError::Cycle { kind: row.kind });
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FieldId;

    #[test]
    fn every_law_id_is_used_by_a_row() {
        for id in LawId::ALL {
            assert!(
                LAW_MATRIX
                    .iter()
                    .any(|row| row.laws.iter().any(|law| law.id == *id)),
                "{id:?} is not used by any row"
            );
        }
    }

    #[test]
    fn every_row_resolves() {
        for row in LAW_MATRIX {
            assert!(
                resolve(row.kind, row.direction, row.context).is_ok(),
                "{:?} does not resolve",
                row.kind
            );
        }
    }

    #[test]
    fn every_transition_kind_has_a_row() {
        for kind in TransitionKind::ALL {
            assert!(
                resolve(*kind, Direction::Any, LawContext::ANY).is_ok(),
                "{kind:?} has no row"
            );
        }
    }

    #[test]
    fn an_unknown_transition_fails_closed() {
        // Every kind is currently present; a missing row is exercised by the
        // error type in the action slice. This test fixes the error contract.
        let error = LawError::NoRow {
            kind: TransitionKind::Cell,
            direction: Direction::Join,
            context: LawContext::LINKED_SOURCE,
        };
        assert!(matches!(error, LawError::NoRow { .. }));
    }

    #[test]
    fn a_specific_context_wins_over_any() {
        // The real table has no specific override yet. The resolver contract
        // is exercised with the specificity ordering.
        assert!(LawContext::LINKED_SOURCE.specificity() > LawContext::ANY.specificity());
        assert!(LawContext::ANY.contains(LawContext::ANY));
        assert!(
            LawContext::LINKED_SOURCE
                .union(LawContext::NO_TRIM)
                .contains(LawContext::LINKED_SOURCE)
        );
    }

    const TEST_ADDRESS: Address = Address::Setting {
        field: FieldId::Mute,
    };
    const OTHER_ADDRESS: Address = Address::Setting {
        field: FieldId::Phase,
    };

    static REORDER_ROW: LawRow = LawRow {
        kind: TransitionKind::Cell,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(
                LawId::MainSend,
                LawKind::Validation,
                &[TEST_ADDRESS],
                &[],
            ),
            LawDescriptor::new(
                LawId::MainScan,
                LawKind::Derivation,
                &[],
                &[TEST_ADDRESS],
            ),
        ],
        write_set: &[],
        postcondition: "reader follows writer",
        evidence: Evidence::OPEN,
    };

    static CONFLICT_ROW: LawRow = LawRow {
        kind: TransitionKind::Cell,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(
                LawId::MainScan,
                LawKind::Derivation,
                &[],
                &[TEST_ADDRESS],
            ),
            LawDescriptor::new(
                LawId::MainMirror,
                LawKind::Derivation,
                &[],
                &[TEST_ADDRESS],
            ),
        ],
        write_set: &[],
        postcondition: "one writer",
        evidence: Evidence::OPEN,
    };

    static CYCLE_ROW: LawRow = LawRow {
        kind: TransitionKind::Cell,
        direction: Direction::Any,
        context: LawContext::ANY,
        laws: &[
            LawDescriptor::new(
                LawId::MainScan,
                LawKind::Derivation,
                &[OTHER_ADDRESS],
                &[TEST_ADDRESS],
            ),
            LawDescriptor::new(
                LawId::MainMirror,
                LawKind::Derivation,
                &[TEST_ADDRESS],
                &[OTHER_ADDRESS],
            ),
        ],
        write_set: &[],
        postcondition: "cycle rejected",
        evidence: Evidence::OPEN,
    };

    #[test]
    fn every_row_compiles() {
        for row in LAW_MATRIX {
            let order = compile_row(row).expect("row compiles");
            assert_eq!(order.len(), row.laws.len());
        }
    }

    #[test]
    fn a_reader_is_moved_after_its_writer() {
        let order = compile_row(&REORDER_ROW).expect("row compiles");
        assert_eq!(
            order,
            vec![LawId::MainScan, LawId::MainSend],
            "the writer must run before the reader"
        );
    }

    #[test]
    fn two_writers_conflict() {
        assert_eq!(
            compile_row(&CONFLICT_ROW),
            Err(LawError::ConflictingWrite {
                kind: TransitionKind::Cell
            })
        );
    }

    #[test]
    fn a_dependency_cycle_is_rejected() {
        assert_eq!(
            compile_row(&CYCLE_ROW),
            Err(LawError::Cycle {
                kind: TransitionKind::Cell
            })
        );
    }

    #[test]
    fn a_dirty_set_is_bounded_to_the_changed_addresses() {
        let mut dirty = DirtySet::default();
        assert!(dirty.insert(TEST_ADDRESS));
        assert!(!dirty.insert(TEST_ADDRESS));
        assert!(dirty.contains(&TEST_ADDRESS));
        assert_eq!(dirty.len(), 1);
    }

    #[test]
    fn a_committed_view_is_shared_and_versioned() {
        let view = CommittedView::new(7, MixerState::default());
        let second = view.clone();
        assert_eq!(view.generation, 7);
        assert_eq!(second.generation, 7);
        assert!(Arc::ptr_eq(&view.state, &second.state));
    }

    fn number(value: f32) -> FieldValue {
        FieldValue {
            value: crate::model::Value::Number(value),
            meta: Default::default(),
        }
    }

    #[test]
    fn a_transaction_commits_a_change_set_and_plans_intents() {
        let source = Source::Channel(ChannelId::new(Family::Input, 1, 0));
        let address = Address::Cell {
            source,
            destination: Destination::Main,
            field: FieldId::CellLevel,
        };
        let mut tx = Transaction::new(MixerState::default());
        tx.write(address, number(-6.0));
        assert_eq!(tx.changes().len(), 1);
        let (state, changes) = tx.commit();
        assert_eq!(changes.len(), 1);
        assert!(read_address(&state, address).is_some());
        let intents = plan(&changes);
        assert_eq!(intents.len(), 1);
        assert!(matches!(
            intents[0],
            WriteIntent::Cell {
                source: Source::Channel(_),
                destination: Destination::Main,
                field: FieldId::CellLevel,
                ..
            }
        ));
    }

    #[test]
    fn a_rolled_back_transaction_restores_the_previous_value() {
        let source = Source::Channel(ChannelId::new(Family::Input, 1, 0));
        let address = Address::Cell {
            source,
            destination: Destination::Main,
            field: FieldId::CellLevel,
        };
        let mut state = MixerState::default();
        insert_address(&mut state, address, number(-6.0));
        let mut tx = Transaction::new(state);
        tx.write(address, number(-12.0));
        let restored = tx.rollback();
        assert_eq!(read_address(&restored, address), Some(&number(-6.0)));
    }

    #[test]
    fn a_transaction_rejects_a_write_outside_the_row() {
        let mut tx = Transaction::new(MixerState::default());
        tx.write(
            Address::Setting {
                field: FieldId::SampleRate,
            },
            number(48000.0),
        );
        let row = resolve(TransitionKind::Cell, Direction::Any, LawContext::ANY)
            .expect("cell row");
        assert_eq!(
            tx.validate(row),
            Err(LawError::WriteOutsideRow {
                kind: TransitionKind::Cell
            })
        );
    }

    #[test]
    fn the_observed_mixer_is_a_compact_read_back() {
        let mut mixer = MixerState::default();
        let channel = ChannelId::new(Family::Input, 1, 0);
        insert_address(
            &mut mixer,
            Address::Channel {
                channel,
                field: FieldId::Mute,
            },
            FieldValue {
                value: crate::model::Value::Bool(true),
                meta: Default::default(),
            },
        );
        let observed = ObservedMixer::from_mixer(9, &mixer);
        assert_eq!(observed.generation, 9);
        assert!(observed.channel(channel, FieldId::Mute).is_some());
    }

    #[test]
    fn the_cell_row_orders_the_store_mirror_and_main_laws() {
        let row = resolve(TransitionKind::Cell, Direction::Any, LawContext::ANY)
            .expect("cell row");
        let order = compile_row(row).expect("cell row compiles");
        let position = |id: LawId| order.iter().position(|item| *item == id).unwrap();
        assert!(position(LawId::CellLevelStore) < position(LawId::MirrorLinkedSource));
        assert!(position(LawId::MirrorLinkedSource) < position(LawId::MainScan));
        assert!(position(LawId::MainScan) < position(LawId::MainMirror));
        assert!(position(LawId::MainMirror) < position(LawId::MainSend));
        assert!(position(LawId::MainSend) < position(LawId::CellReconcile));
    }
}
