//! Remote protocol mapping table.
//!
//! This module maps the semantic field identities to the TotalMix Remote
//! properties and record kinds, and it owns the per-family served property
//! lists. The serializer reads those lists. The table is deliberately separate
//! from the device map and from the field registry, so a Remote property
//! number never becomes a state key.

#![allow(dead_code)]

use std::sync::LazyLock;

use crate::mixer_model::{Family, FieldId};

/// The shape of one Remote record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteKind {
    /// A channel-block property.
    Channel { property: u16 },
    /// A mixer-cell property: 0 level, 1 pan, 2 flags.
    Cell { property: u16 },
    /// A block-4 output-fader property: 0 level, 1 balance, 2 property.
    Fader { property: u16 },
    /// A block-5 name record. `base` is the chunk-0 property.
    Name { base: u16 },
    /// A monitor or settings property. `property` is 0 when the mapping is open.
    Monitor { property: u16 },
    /// A host-only value with no Remote record.
    Internal,
    /// A served field whose Remote mapping is not settled.
    Open,
}

/// One semantic field and the families that expose it.
struct ChannelField {
    field: FieldId,
    kind: RemoteKind,
    writable: bool,
    families: &'static [Family],
}

const ALL_FAMILIES: &[Family] = &[Family::Input, Family::Playback, Family::Output];
const INPUT_FAMILY: &[Family] = &[Family::Input];
const OUTPUT_FAMILY: &[Family] = &[Family::Output];
const INPUT_OUTPUT: &[Family] = &[Family::Input, Family::Output];
const INPUT_PLAYBACK: &[Family] = &[Family::Input, Family::Playback];
const PLAYBACK_FAMILY: &[Family] = &[Family::Playback];
const PLAYBACK_OUTPUT: &[Family] = &[Family::Playback, Family::Output];

/// The current served-channel Remote properties.
static CHANNEL_FIELDS: &[ChannelField] = &[
    ChannelField { field: FieldId::Label, kind: RemoteKind::Name { base: 0x0001 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Link, kind: RemoteKind::Channel { property: 0x0000 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Mute, kind: RemoteKind::Channel { property: 0x0002 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::FxReturn, kind: RemoteKind::Channel { property: 0x0003 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::ReferenceLevel, kind: RemoteKind::Channel { property: 0x0004 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::Status04, kind: RemoteKind::Channel { property: 0x0004 }, writable: false, families: PLAYBACK_FAMILY },
    ChannelField { field: FieldId::PreampGain, kind: RemoteKind::Channel { property: 0x0005 }, writable: true, families: INPUT_FAMILY },
    ChannelField { field: FieldId::ChannelGain, kind: RemoteKind::Channel { property: 0x0005 }, writable: false, families: PLAYBACK_OUTPUT },
    ChannelField { field: FieldId::Status06, kind: RemoteKind::Channel { property: 0x0006 }, writable: false, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Phase, kind: RemoteKind::Channel { property: 0x0007 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::MsCoding, kind: RemoteKind::Channel { property: 0x0008 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Width, kind: RemoteKind::Channel { property: 0x0009 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Pfl, kind: RemoteKind::Channel { property: 0x000a }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::FxSend, kind: RemoteKind::Channel { property: 0x000b }, writable: true, families: INPUT_PLAYBACK },
    ChannelField { field: FieldId::Status0b, kind: RemoteKind::Channel { property: 0x000b }, writable: false, families: OUTPUT_FAMILY },
    ChannelField { field: FieldId::Loopback, kind: RemoteKind::Channel { property: 0x000c }, writable: false, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Phantom, kind: RemoteKind::Channel { property: 0x000d }, writable: true, families: INPUT_FAMILY },
    ChannelField { field: FieldId::Status0d, kind: RemoteKind::Channel { property: 0x000d }, writable: false, families: PLAYBACK_OUTPUT },
    ChannelField { field: FieldId::Instrument, kind: RemoteKind::Channel { property: 0x000e }, writable: true, families: INPUT_FAMILY },
    ChannelField { field: FieldId::Status0e, kind: RemoteKind::Channel { property: 0x000e }, writable: false, families: PLAYBACK_OUTPUT },
    ChannelField { field: FieldId::Record, kind: RemoteKind::Channel { property: 0x000f }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::AutoSet, kind: RemoteKind::Channel { property: 0x0010 }, writable: true, families: INPUT_FAMILY },
    ChannelField { field: FieldId::Status10, kind: RemoteKind::Channel { property: 0x0010 }, writable: false, families: PLAYBACK_OUTPUT },
    ChannelField { field: FieldId::TalkbackSelect, kind: RemoteKind::Channel { property: 0x0011 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::NoTrim, kind: RemoteKind::Channel { property: 0x0012 }, writable: false, families: ALL_FAMILIES },
    ChannelField { field: FieldId::MirrorTo, kind: RemoteKind::Channel { property: 0x0013 }, writable: false, families: ALL_FAMILIES },
    ChannelField { field: FieldId::Pad, kind: RemoteKind::Channel { property: 0x0014 }, writable: true, families: INPUT_FAMILY },
    ChannelField { field: FieldId::Status14, kind: RemoteKind::Channel { property: 0x0014 }, writable: false, families: PLAYBACK_OUTPUT },
    ChannelField { field: FieldId::LowCutEnabled, kind: RemoteKind::Channel { property: 0x0015 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqEnabled, kind: RemoteKind::Channel { property: 0x0016 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::LowCutSlope, kind: RemoteKind::Channel { property: 0x0017 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::LowCutFreq, kind: RemoteKind::Channel { property: 0x0018 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand1Freq, kind: RemoteKind::Channel { property: 0x0019 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand1Q, kind: RemoteKind::Channel { property: 0x001a }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand1Gain, kind: RemoteKind::Channel { property: 0x001b }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand2Freq, kind: RemoteKind::Channel { property: 0x001c }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand2Q, kind: RemoteKind::Channel { property: 0x001d }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand2Gain, kind: RemoteKind::Channel { property: 0x001e }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand3Freq, kind: RemoteKind::Channel { property: 0x001f }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand3Q, kind: RemoteKind::Channel { property: 0x0020 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand3Gain, kind: RemoteKind::Channel { property: 0x0021 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand1Type, kind: RemoteKind::Channel { property: 0x0022 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::EqBand3Type, kind: RemoteKind::Channel { property: 0x0023 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::AutoLevelEnabled, kind: RemoteKind::Channel { property: 0x0024 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::DynamicsEnabled, kind: RemoteKind::Channel { property: 0x0025 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::AutoMaxGain, kind: RemoteKind::Channel { property: 0x0026 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::AutoHeadroom, kind: RemoteKind::Channel { property: 0x0027 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::AutoRise, kind: RemoteKind::Channel { property: 0x0028 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::CompGain, kind: RemoteKind::Channel { property: 0x0029 }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::CompAttack, kind: RemoteKind::Channel { property: 0x002a }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::CompRelease, kind: RemoteKind::Channel { property: 0x002b }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::CompThreshold, kind: RemoteKind::Channel { property: 0x002c }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::CompRatio, kind: RemoteKind::Channel { property: 0x002d }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::ExpThreshold, kind: RemoteKind::Channel { property: 0x002e }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::ExpRatio, kind: RemoteKind::Channel { property: 0x002f }, writable: true, families: INPUT_OUTPUT },
    ChannelField { field: FieldId::HideState, kind: RemoteKind::Channel { property: 0x0030 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::LayoutOpenClose, kind: RemoteKind::Channel { property: 0x0032 }, writable: false, families: INPUT_FAMILY },
    ChannelField { field: FieldId::Reserved1, kind: RemoteKind::Channel { property: 0x0033 }, writable: true, families: ALL_FAMILIES },
    ChannelField { field: FieldId::OutputStripLevel, kind: RemoteKind::Internal, writable: false, families: OUTPUT_FAMILY },
    ChannelField { field: FieldId::OutputStripBalance, kind: RemoteKind::Internal, writable: false, families: OUTPUT_FAMILY },
    // Leaf 0x31 is the remote-controls visibility mask. It is host
    // state and is never served (decode: served = "no" on every
    // family); the row exists so a client set lands on the host
    // field. Channel trim is a TC host gain with no wire property.
    ChannelField { field: FieldId::RemoteControls, kind: RemoteKind::Channel { property: 0x0031 }, writable: true, families: ALL_FAMILIES },
];

/// One channel Remote row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelRemoteRow {
    pub family: Family,
    pub field: FieldId,
    pub kind: RemoteKind,
    pub writable: bool,
}

/// The expanded channel rows, one per family.
pub static CHANNEL_ROWS: LazyLock<Vec<ChannelRemoteRow>> = LazyLock::new(|| {
    let mut rows = Vec::new();
    for field in CHANNEL_FIELDS {
        for &family in field.families {
            rows.push(ChannelRemoteRow {
                family,
                field: field.field,
                kind: field.kind,
                writable: field.writable,
            });
        }
    }
    rows
});

/// The fields the odd side of a linked pair still serves.
///
/// The device serves three properties on both channels of a linked pair:
/// gain (`0x0005`), phase (`0x0007`) and group mask (`0x0033`). Every other
/// field is stored once on the even channel.
static HIDDEN_FIELDS: &[FieldId] = &[
    FieldId::PreampGain,
    FieldId::ChannelGain,
    FieldId::Phase,
    FieldId::Reserved1,
];

fn family_index(family: Family) -> usize {
    match family {
        Family::Input => 0,
        Family::Playback => 1,
        Family::Output => 2,
    }
}

/// The Remote channel properties the device serves, by family.
///
/// The model builder walks one static order table
/// (`DAT_1401eded0` in the decoder):
///
/// - base fields `0x0000..0x0014` and `0x0030`;
/// - DSP fields `0x0015..0x002f` when the model has the DSP;
/// - Room EQ fields `0x0034..0x0054` when the model has Room EQ;
/// - `0x0032` on input only and `0x0033` on every family;
/// - `0x0031` (remote-controls mask) on no family: host state, never served.
///
/// Name and link records are pushed separately by the serializer, so they
/// are absent from this list. The map carries the DSP fields for input and
/// output, so the list is the UCX shape. A model without the DSP serves a
/// subset; its strip reader has no value for those fields and emits no
/// record.
static SERVED_PROPERTIES: LazyLock<[Vec<u16>; 3]> = LazyLock::new(|| {
    let mut served: [Vec<u16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for row in CHANNEL_ROWS.iter() {
        let RemoteKind::Channel { property } = row.kind else {
            continue;
        };
        if row.field == FieldId::Link || row.field == FieldId::RemoteControls {
            continue;
        }
        served[family_index(row.family)].push(property);
    }
    for properties in &mut served {
        properties.sort_unstable();
        properties.dedup();
    }
    served
});

/// The Remote channel properties the device serves, by family.
pub fn served_properties(family: Family) -> &'static [u16] {
    &SERVED_PROPERTIES[family_index(family)]
}

/// The properties the hidden side of a linked pair still carries.
static HIDDEN_PROPERTIES: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let mut properties: Vec<u16> = CHANNEL_ROWS
        .iter()
        .filter(|row| HIDDEN_FIELDS.contains(&row.field))
        .filter_map(|row| match row.kind {
            RemoteKind::Channel { property } => Some(property),
            _ => None,
        })
        .collect();
    properties.sort_unstable();
    properties.dedup();
    properties
});

/// The properties the hidden side of a linked pair still carries.
pub fn hidden_properties() -> &'static [u16] {
    &HIDDEN_PROPERTIES
}

/// The cell rows: level, pan and flags.
pub static CELL_ROWS: &[(FieldId, RemoteKind, bool)] = &[
    (FieldId::CellLevel, RemoteKind::Cell { property: 0 }, true),
    (FieldId::CellPan, RemoteKind::Cell { property: 1 }, true),
    (FieldId::CellFlags, RemoteKind::Cell { property: 2 }, true),
];

/// The block-4 output-fader rows.
pub static FADER_ROWS: &[(FieldId, RemoteKind, bool)] = &[
    (FieldId::OutputFaderLevel, RemoteKind::Fader { property: 0 }, true),
    (FieldId::OutputFaderBalance, RemoteKind::Fader { property: 1 }, true),
    (FieldId::OutputFaderProperty, RemoteKind::Fader { property: 2 }, true),
];

/// Fields whose Remote mapping is still open or host-only.
pub static OPEN_ROWS: &[(FieldId, RemoteKind, bool)] = &[
    (FieldId::MonitorLevel, RemoteKind::Open, false),
    (FieldId::MonitorMute, RemoteKind::Open, false),
    (FieldId::SampleRate, RemoteKind::Open, false),
    (FieldId::ClockSource, RemoteKind::Open, false),
    (FieldId::Pitch, RemoteKind::Open, false),
];

/// Look up the channel row for one semantic field.
pub fn channel(family: Family, field: FieldId) -> Option<&'static ChannelRemoteRow> {
    CHANNEL_ROWS
        .iter()
        .find(|row| row.family == family && row.field == field)
}

/// Reverse lookup: the semantic field for one channel property.
pub fn channel_field(family: Family, property: u16) -> Option<FieldId> {
    CHANNEL_ROWS
        .iter()
        .find(|row| row.family == family && matches!(row.kind, RemoteKind::Channel { property: p } if p == property))
        .map(|row| row.field)
}

/// The Remote channel property that serves one semantic field.
pub fn channel_property(family: Family, field: FieldId) -> Option<u16> {
    match channel(family, field)?.kind {
        RemoteKind::Channel { property } => Some(property),
        _ => None,
    }
}

// Reserved for documentation and later protocol-map consumers.
#[allow(dead_code)]
fn _kind_name(kind: RemoteKind) -> &'static str {
    match kind {
        RemoteKind::Channel { .. } => "channel",
        RemoteKind::Cell { .. } => "cell",
        RemoteKind::Fader { .. } => "fader",
        RemoteKind::Name { .. } => "name",
        RemoteKind::Monitor { .. } => "monitor",
        RemoteKind::Internal => "internal",
        RemoteKind::Open => "open",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer_model::{Scope, REGISTRY};
    use std::collections::BTreeSet;

    #[test]
    fn every_served_channel_field_has_a_row() {
        for spec in REGISTRY {
            if !spec.scopes.contains(&Scope::Channel) {
                continue;
            }
            for &family in spec.families {
                if spec.id == FieldId::ChannelTrim {
                    // Host-only gain with no wire property: trim travels
                    // on the TC link, never as a Remote record.
                    assert!(channel(family, spec.id).is_none(), "{:?} / {:?}", spec.id, family);
                    continue;
                }
                if matches!(
                    spec.id,
                    FieldId::OutputFaderLevel
                        | FieldId::OutputFaderBalance
                        | FieldId::OutputFaderProperty
                ) {
                    assert!(FADER_ROWS.iter().any(|(field, _, _)| *field == spec.id));
                    continue;
                }
                assert!(
                    channel(family, spec.id).is_some(),
                    "{:?} / {:?}",
                    spec.id,
                    family
                );
            }
        }
        for field in [
            FieldId::MonitorLevel,
            FieldId::MonitorMute,
            FieldId::SampleRate,
            FieldId::ClockSource,
            FieldId::Pitch,
        ] {
            assert!(OPEN_ROWS.iter().any(|(row_field, _, _)| *row_field == field));
        }
        for field in [FieldId::CellLevel, FieldId::CellPan, FieldId::CellFlags] {
            assert!(CELL_ROWS.iter().any(|(row_field, _, _)| *row_field == field));
        }
    }

    #[test]
    fn channel_rows_are_unique() {
        let keys: BTreeSet<_> = CHANNEL_ROWS
            .iter()
            .map(|row| (row.family, row.field))
            .collect();
        assert_eq!(keys.len(), CHANNEL_ROWS.len());
    }

    #[test]
    fn status_rows_are_not_writable() {
        for row in CHANNEL_ROWS.iter().filter(|row| {
            matches!(
                row.field,
                FieldId::Status04
                    | FieldId::ChannelGain
                    | FieldId::Status06
                    | FieldId::Status0b
                    | FieldId::Status0d
                    | FieldId::Status0e
                    | FieldId::Status10
                    | FieldId::Status14
                    | FieldId::NoTrim
                    | FieldId::MirrorTo
                    | FieldId::Loopback
                    | FieldId::LayoutOpenClose
            )
        }) {
            assert!(!row.writable, "{:?}", row.field);
        }
    }

    #[test]
    fn the_layout_rows_are_host_writable() {
        for field in [FieldId::HideState, FieldId::Reserved1, FieldId::RemoteControls] {
            let row = CHANNEL_ROWS
                .iter()
                .find(|row| row.field == field)
                .unwrap_or_else(|| panic!("{field:?} row"));
            assert!(row.writable, "{field:?}");
        }
    }

    #[test]
    fn the_remote_channel_properties_are_distinct_per_family() {
        for family in [Family::Input, Family::Playback, Family::Output] {
            let mut seen = BTreeSet::new();
            for row in CHANNEL_ROWS.iter().filter(|row| row.family == family) {
                if let RemoteKind::Channel { property } = row.kind {
                    assert!(seen.insert(property), "{family:?} property {property:#06x}");
                }
            }
        }
    }

    fn range(start: u16, end: u16) -> Vec<u16> {
        (start..=end).collect()
    }

    #[test]
    fn served_properties_match_the_decoded_order_table() {
        let mut input = range(0x0002, 0x0030);
        input.extend([0x0032, 0x0033]);
        let mut playback = range(0x0002, 0x0014);
        playback.extend([0x0030, 0x0033]);
        let mut output = range(0x0002, 0x0030);
        output.push(0x0033);

        assert_eq!(served_properties(Family::Input), input);
        assert_eq!(served_properties(Family::Playback), playback);
        assert_eq!(served_properties(Family::Output), output);
    }

    #[test]
    fn the_extra_served_properties_are_the_status_records() {
        // The legacy strip constants are the fields the host model reads.
        // The remaining served properties are status or static records that
        // serialize.rs emits from its status defaults. Keeping the split
        // explicit proves the new served list does not change the blob.
        use crate::reset_defaults::{
            INPUT_FIELDS, OUTPUT_FIELDS, PLAYBACK_FIELDS,
        };

        fn extras(family: Family, legacy: &[u16]) -> Vec<u16> {
            served_properties(family)
                .iter()
                .copied()
                .filter(|property| !legacy.contains(property))
                .collect()
        }

        assert_eq!(
            extras(Family::Input, INPUT_FIELDS),
            [0x0006, 0x000c, 0x0012, 0x0013, 0x0030, 0x0032]
        );
        let status_playback = [0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0014, 0x0030];
        assert_eq!(extras(Family::Playback, PLAYBACK_FIELDS), status_playback);
        assert_eq!(extras(Family::Output, OUTPUT_FIELDS), status_playback);
    }

    #[test]
    fn hidden_properties_match_the_linked_pair_law() {
        assert_eq!(hidden_properties(), [0x0005, 0x0007, 0x0033]);
    }

    #[test]
    fn the_served_property_lists_are_sorted_and_unique() {
        for family in [Family::Input, Family::Playback, Family::Output] {
            let properties = served_properties(family);
            assert!(properties.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let hidden = hidden_properties();
        assert!(hidden.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
