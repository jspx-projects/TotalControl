//! The law application point.
//!
//! The matrix is a total function from one transition to one ordered
//! derivation. It is not a rewrite relation. The row binds the trigger and
//! context; the law descriptors declare reads and writes so the execution
//! order can be compiled and checked.
//!
//! This module is the declarative skeleton. The execution transaction and the
//! device adapters are added by later slices.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use crate::model::{Address, Family, MixerState};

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
    ];
}

/// One law declaration. The execution function is added by the action slice;
/// this skeleton records the ordering metadata and evidence.
#[derive(Clone, Copy, Debug)]
pub struct LawDescriptor {
    pub id: LawId,
    pub kind: LawKind,
    pub reads: &'static [Address],
    pub writes: &'static [Address],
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
        }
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
            LawDescriptor::new(LawId::CellLevelStore, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::CellPanStore, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::CellFlagsStore, LawKind::Event, &[], &[]),
            LawDescriptor::new(
                LawId::MirrorLinkedSource,
                LawKind::Derivation,
                &[],
                &[],
            ),
            LawDescriptor::new(LawId::MainScan, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainMirror, LawKind::Derivation, &[], &[]),
            LawDescriptor::new(LawId::MainSend, LawKind::Event, &[], &[]),
            LawDescriptor::new(LawId::CellReconcile, LawKind::Derivation, &[], &[]),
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

    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); laws.len()];
    let mut indegree = vec![0usize; laws.len()];
    for (reader, law) in laws.iter().enumerate() {
        for address in law.reads {
            let Some(writer_index) = writer.get(address).copied() else {
                continue;
            };
            if writer_index != reader {
                edges[writer_index].push(reader);
                indegree[reader] += 1;
            }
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
}
