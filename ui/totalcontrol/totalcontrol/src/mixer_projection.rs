//! Read projection from a live device into the mixer-state model.
//!
//! The projection is read-only. It builds [`MixerState`] from an
//! [`RmeDevice`] and a [`DeviceProfile`]. The serializer serves the projected
//! channel, cell and Main-display values through the Remote map. It does not
//! write the device.
//!
//! Channels, hardware matrix cells, the Main display row, settings and the
//! Control Room monitor paths and globals are projected. A monitor path's
//! level and mute project from its assigned output pair's fader and mute; the
//! device has no distinct monitor level or mute register.
//!
//! Decisions this projection implements:
//!
//! - `Label` holds the user label only. It is empty when the device name is
//!   the profile factory name, which keeps the current empty-name wire policy.
//! - `CellLevel` is the served cell leaf, including the link/split display
//!   offset. The physical DSP gain behind the cell is not modelled.
//! - `NoTrim` is model-owned host state used by the Main-display scan. The
//!   served `0x0012` record still comes from the seed/status path.
//! - Status and static channel records are not projected; the served state
//!   keeps its seed/status path for them.
//! - Device cell-array row 1 has no wire record and is omitted.
//! - The Listen input source keeps its Main display unknown. Reading the
//!   device's stored row 0 is a later read-path item.
//! - Only the solo cell flag is decoded. The model preserves the raw flag word
//!   when it receives one; the device API exposes solo only.

#![allow(dead_code)]

use std::collections::BTreeMap;

use totalcontrol_core::channel::{
    ChannelId as DeviceChannelId, InputChannel, OutputChannel, PlaybackChannel,
};
use totalcontrol_core::RmeDevice;

use crate::driver_map::{self, DeviceWrite};
use crate::mixer_model::{
    Authority, CellFlags, CellState, ChannelId, ChannelState, Destination, Family, FieldId,
    FieldKind, FieldSpec, FieldValue, MixerState, MonitorPath, PathId, Persistence, Scope,
    SemanticRole, Source, Storage, Sync, Value, ValueMeta, REGISTRY, STATUS_FIELDS,
};
use crate::mixer_profile::{ChannelSpec, DeviceProfile};
use crate::remote_map::{self, RemoteKind};
use crate::reset_defaults;

/// The silence level, in dB.
const SILENCE_DB: f32 = -300.0;

/// The created but unrouted split-cell level: `-300 + 6.02`.
const SPLIT_OFF_DB: f32 = SILENCE_DB + 6.02;

/// Project the live device into the mixer-state model.
pub fn project<D: RmeDevice>(device: &D, profile: &DeviceProfile) -> MixerState {
    let mut state = MixerState::default();
    project_channels(device, profile, &mut state);
    project_cells(device, profile, &mut state);
    project_settings(device, profile, &mut state);
    project_monitor(device, profile, &mut state);
    state
}

fn project_channels<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    for (index, channel) in device.inputs().iter().enumerate() {
        if let Some(id) = family_id(profile, Family::Input, index) {
            state
                .channels
                .insert(id, project_input(device, profile, id, channel, index));
        }
    }
    for (index, channel) in device.playbacks().iter().enumerate() {
        if let Some(id) = family_id(profile, Family::Playback, index) {
            state
                .channels
                .insert(id, project_playback(device, profile, id, channel, index));
        }
    }
    for (index, channel) in device.outputs().iter().enumerate() {
        if let Some(id) = output_id(device, profile, index) {
            state
                .channels
                .insert(id, project_output(device, profile, id, channel, index));
        }
    }
}

fn project_input<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    id: ChannelId,
    channel: &InputChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    let label = user_label(profile, id, &channel.name);
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Input)
    }) {
        if STATUS_FIELDS.contains(&spec.id) {
            continue;
        }
        let authority = channel_authority(profile, Family::Input, spec.id);
        if matches!(authority, Authority::None) {
            continue;
        }
        let value = if spec.id == FieldId::ReferenceLevel
            && driver_map::is_ucx_profile(profile)
            && (4..8).contains(&index)
        {
            // Inputs 5-8 are one reference group.  The group setting is the
            // authority; the per-channel leaves are its projection.
            Some(Value::Number(device.settings().line_in_ref_58 as f32))
        } else if spec.id == FieldId::ReferenceLevel
            && driver_map::is_uc_profile(profile)
            && index < 8
        {
            // The UC line inputs share one Gain-tab reference group.
            Some(Value::Number(device.settings().line_in_ref as f32))
        } else {
            channel_value(
                Family::Input,
                spec,
                &label,
                device.input_pair_linked(index / 2),
                Some(channel.trim),
                |property| reset_defaults::read_input(channel, property),
            )
        };
        if let Some(value) = value {
            fields.insert(
                spec.id,
                FieldValue {
                    value,
                    meta: meta_for(spec, authority),
                },
            );
        }
    }
    ChannelState { fields }
}

fn project_playback<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    id: ChannelId,
    channel: &PlaybackChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    let label = user_label(profile, id, &channel.name);
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Playback)
    }) {
        if STATUS_FIELDS.contains(&spec.id) {
            continue;
        }
        let authority = channel_authority(profile, Family::Playback, spec.id);
        if matches!(authority, Authority::None) {
            continue;
        }
        let value = channel_value(
            Family::Playback,
            spec,
            &label,
            device.playback_linked(index / 2),
            Some(channel.trim),
            |property| reset_defaults::read_playback(channel, property),
        );
        if let Some(value) = value {
            fields.insert(
                spec.id,
                FieldValue {
                    value,
                    meta: meta_for(spec, authority),
                },
            );
        }
    }
    ChannelState { fields }
}

fn project_output<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    id: ChannelId,
    channel: &OutputChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    let side = index % 2;
    let label = user_label(profile, id, &channel.name);
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Output)
    }) {
        if STATUS_FIELDS.contains(&spec.id) {
            continue;
        }
        let authority = channel_authority(profile, Family::Output, spec.id);
        if matches!(authority, Authority::None) {
            continue;
        }
        let value = match spec.id {
            FieldId::OutputFaderLevel => Some(Value::Number(linear_to_db(channel.volume))),
            FieldId::OutputFaderBalance => Some(Value::Number(channel.balance as f32 / 100.0)),
            FieldId::OutputFaderProperty => Some(Value::Number(0.0)),
            FieldId::NoTrim => Some(Value::Bool(channel.no_trim)),
            // The output references are one group for Phones and one for
            // the line-output pairs.  Project the group setting so the
            // channel leaves and the group never disagree.
            FieldId::ReferenceLevel => {
                if driver_map::is_uc_profile(profile) {
                    // The UC output property 0x0004 is the raw Chan Level
                    // strip leaf, stored per channel.
                    Some(Value::Number(channel.strip_level))
                } else if driver_map::is_ucx_profile(profile) && index < 2 {
                    Some(Value::Number(device.settings().phones_ref as f32))
                } else if driver_map::is_ucx_profile(profile) && index < 8 {
                    Some(Value::Number(device.settings().line_out_ref as f32))
                } else {
                    channel_value(
                        Family::Output,
                        spec,
                        &label,
                        device.output_linked(index / 2),
                        None,
                        |property| reset_defaults::read_output(channel, property, side),
                    )
                }
            }
            FieldId::OutputStripLevel | FieldId::OutputStripBalance => None,
            _ => channel_value(
                Family::Output,
                spec,
                &label,
                device.output_linked(index / 2),
                None,
                |property| reset_defaults::read_output(channel, property, side),
            ),
        };
        if let Some(value) = value {
            fields.insert(
                spec.id,
                FieldValue {
                    value,
                    meta: meta_for(spec, authority),
                },
            );
        }
    }
    ChannelState { fields }
}

fn channel_value<F>(
    family: Family,
    spec: &FieldSpec,
    label: &str,
    linked: bool,
    trim: Option<f32>,
    read: F,
) -> Option<Value>
where
    F: FnOnce(u16) -> Option<f32>,
{
    match spec.id {
        FieldId::Label => Some(Value::Text(label.to_string())),
        FieldId::Link => Some(Value::Bool(linked)),
        FieldId::ChannelTrim => trim.map(Value::Number),
        FieldId::OutputFaderLevel
        | FieldId::OutputFaderBalance
        | FieldId::OutputFaderProperty
        | FieldId::OutputStripLevel
        | FieldId::OutputStripBalance => None,
        _ => {
            let row = remote_map::channel(family, spec.id)?;
            let RemoteKind::Channel { property } = row.kind else {
                return None;
            };
            let value = read(property)?;
            Some(value_from_spec(spec, value))
        }
    }
}

fn value_from_spec(spec: &FieldSpec, value: f32) -> Value {
    if matches!(spec.kind, FieldKind::Bool) {
        Value::Bool(value >= 0.5)
    } else {
        Value::Number(value)
    }
}

fn meta_for(spec: &FieldSpec, authority: Authority) -> ValueMeta {
    match authority {
        Authority::Host => ValueMeta::new(
            Authority::Host,
            Sync::InSync,
            Storage::Primary,
            Persistence::Snapshot,
        ),
        Authority::Device => {
            if matches!(spec.role, SemanticRole::Telemetry) {
                ValueMeta::new(
                    Authority::Device,
                    Sync::Reported,
                    Storage::MirroredCache,
                    Persistence::Never,
                )
            } else {
                ValueMeta::new(
                    Authority::Device,
                    Sync::Reported,
                    Storage::Primary,
                    Persistence::Snapshot,
                )
            }
        }
        _ => ValueMeta::default(),
    }
}

fn profile_channel<'a>(profile: &'a DeviceProfile, id: ChannelId) -> Option<&'a ChannelSpec> {
    profile.channels.iter().find(|channel| channel.id == id)
}

/// The user label of one channel.
///
/// The device model carries the display name, not the wire label. The wire
/// label is empty while the name is the profile factory name. The core
/// backend prefixes playback names with `PCM ` and output names with `OUT `;
/// strip that prefix before the comparison.
fn user_label(profile: &DeviceProfile, id: ChannelId, device_name: &str) -> String {
    let Some(channel) = profile_channel(profile, id) else {
        return device_name.to_string();
    };
    let comparable = match id.family {
        Family::Playback => device_name.strip_prefix("PCM ").unwrap_or(device_name),
        Family::Output => device_name.strip_prefix("OUT ").unwrap_or(device_name),
        Family::Input => device_name,
    };
    if comparable == channel.name {
        String::new()
    } else {
        device_name.to_string()
    }
}

fn driver_map_for(profile: &DeviceProfile) -> &'static driver_map::DriverMap {
    driver_map::for_profile(profile)
}

/// The authority of one channel field from the driver map.
///
/// A host-only or unsupported write path means the host owns the value. An
/// open path has no authority yet. Every device write path means the device
/// owns the value. The served output fader is a fader-column row.
fn channel_authority(profile: &DeviceProfile, family: Family, field: FieldId) -> Authority {
    match driver_map_for(profile)
        .row(family, field)
        .map(|row| row.write)
    {
        Some(DeviceWrite::HostOnly) | Some(DeviceWrite::Unsupported) => Authority::Host,
        Some(DeviceWrite::Open) | None => other_authority(profile, field),
        Some(_) => Authority::Device,
    }
}

fn other_authority(profile: &DeviceProfile, field: FieldId) -> Authority {
    let Some((_, ucx, uc, _, _)) = driver_map::OTHER_ROWS
        .iter()
        .find(|(id, _, _, _, _)| *id == field)
    else {
        return Authority::None;
    };
    let write = if driver_map::is_uc_profile(profile) {
        *uc
    } else {
        *ucx
    };
    match write {
        DeviceWrite::HostOnly | DeviceWrite::Unsupported => Authority::Host,
        DeviceWrite::Open => Authority::None,
        _ => Authority::Device,
    }
}

fn cell_authority(profile: &DeviceProfile, field: FieldId) -> Authority {
    let Some((_, ucx, uc, _, _)) = driver_map::CELL_ROWS
        .iter()
        .find(|(id, _, _, _, _)| *id == field)
    else {
        return Authority::None;
    };
    let write = if driver_map::is_uc_profile(profile) {
        *uc
    } else {
        *ucx
    };
    match write {
        DeviceWrite::HostOnly | DeviceWrite::Unsupported => Authority::Host,
        DeviceWrite::Open => Authority::None,
        _ => Authority::Device,
    }
}

/// Read one output cell back from the device.
///
/// The value is the served cell leaf: a linked pair into a split destination
/// carries its +6.02 dB display offset.  `None` for the derived Main row or an
/// address the profile does not have.
pub fn projected_cell<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    family: Family,
    index: usize,
    destination: Destination,
) -> Option<(f32, f32, bool)> {
    let Destination::Output(channel) = destination else {
        return None;
    };
    let position = profile
        .output_display_order
        .iter()
        .position(|candidate| *candidate == channel)?;
    let display_pair = position / 2;
    let side = position % 2;
    let output_pair = device.output_display_order().get(display_pair).copied()?;
    let pair = index / 2;
    let (source_linked, core) = match family {
        Family::Input => (
            device.input_pair_linked(pair),
            DeviceChannelId::Input(index),
        ),
        Family::Playback => (
            device.playback_linked(pair),
            DeviceChannelId::Playback(index),
        ),
        Family::Output => return None,
    };
    let (level, pan) = cell_level_pan(
        device,
        family,
        index,
        core,
        output_pair,
        side,
        source_linked,
        device.output_linked(output_pair),
    );
    let solo = device.solo_at(core, output_pair).unwrap_or(false);
    Some((level, pan, solo))
}

fn project_cells<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    let order = device.output_display_order();
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        for index in 0..count {
            let pair = index / 2;
            let linked = match family {
                Family::Input => device.input_pair_linked(pair),
                Family::Playback => device.playback_linked(pair),
                Family::Output => false,
            };
            if linked && index % 2 == 1 {
                continue;
            }
            let Some(source) = family_id(profile, family, index) else {
                continue;
            };
            let core = match family {
                Family::Input => DeviceChannelId::Input(index),
                Family::Playback => DeviceChannelId::Playback(index),
                Family::Output => continue,
            };
            for output_pair in 0..device.output_pair_count() {
                let output_linked = device.output_linked(output_pair);
                let display_pair = order
                    .iter()
                    .position(|&candidate| candidate == output_pair)
                    .unwrap_or(output_pair);
                for side in 0..2 {
                    let Some(destination) = profile
                        .output_display_order
                        .get(display_pair * 2 + side)
                        .copied()
                    else {
                        continue;
                    };
                    let (level, pan) = cell_level_pan(
                        device,
                        family,
                        index,
                        core,
                        output_pair,
                        side,
                        linked,
                        output_linked,
                    );
                    let solo = device.solo_at(core, output_pair).unwrap_or(false);
                    insert_cell(
                        state,
                        profile,
                        source,
                        Destination::Output(destination),
                        level,
                        pan,
                        solo,
                        false,
                    );
                }
            }
            if linked {
                let odd = index + 1;
                if odd < count {
                    if let Some(odd_source) = family_id(profile, family, odd) {
                        mirror_cells(state, source, odd_source);
                    }
                }
            }
        }
    }
    project_main_cells(device, profile, state);
}

#[allow(clippy::too_many_arguments)]
fn cell_level_pan<D: RmeDevice>(
    device: &D,
    family: Family,
    index: usize,
    core: DeviceChannelId,
    output_pair: usize,
    side: usize,
    source_linked: bool,
    output_linked: bool,
) -> (f32, f32) {
    if output_linked {
        let level = device
            .volume(core, output_pair)
            .map(linear_to_db)
            .unwrap_or(SILENCE_DB);
        return (level, source_pan(device, family, index, output_pair));
    }

    let block = device.matrix_blocks_for_pair(output_pair)[side];
    let level = device.matrix_cell(core, block);
    let level = if source_linked {
        level
            .map(|gain| linear_to_db(gain) + 6.02)
            .unwrap_or(SPLIT_OFF_DB)
    } else {
        level.map(linear_to_db).unwrap_or(SILENCE_DB)
    };
    let pan = device
        .pair_block_balance(core, block)
        .map(|balance| balance as f32 / 100.0)
        .unwrap_or_else(|| {
            if source_linked {
                if side == 0 {
                    -1.0
                } else {
                    1.0
                }
            } else {
                source_pan(device, family, index, output_pair)
            }
        });
    (level, pan)
}

fn source_pan<D: RmeDevice>(
    device: &D,
    family: Family,
    index: usize,
    output_pair: usize,
) -> f32 {
    let pan = match family {
        Family::Input => device
            .inputs()
            .get(index)
            .and_then(|channel| channel.pans.get(output_pair).copied()),
        Family::Playback => device
            .playbacks()
            .get(index)
            .and_then(|channel| channel.pans.get(output_pair).copied()),
        Family::Output => None,
    };
    pan.map(|pan| pan as f32 / 100.0).unwrap_or(0.0)
}

fn mirror_cells(state: &mut MixerState, from: ChannelId, to: ChannelId) {
    let cells: Vec<(Destination, FieldValue, FieldValue, FieldValue)> = state
        .cells
        .iter()
        .filter(|((source, _), _)| *source == Source::Channel(from))
        .map(|((_, destination), cell)| {
            (
                *destination,
                cell.level.clone(),
                cell.pan.clone(),
                cell.flags.clone(),
            )
        })
        .collect();
    for (destination, level, pan, flags) in cells {
        state.cells.insert(
            (Source::Channel(to), destination),
            CellState { level, pan, flags },
        );
    }
}

/// Derive the Main display of one source from a cell lookup.
///
/// This is the `cell_helper_a` scan law shared by the read projection and the
/// live action path. The lookup supplies the level and pan of one destination.
/// `None` when the device does not recompute this source: the input source
/// selected as the Listen channel keeps its stored row.
pub(crate) fn main_display<D, F>(
    device: &D,
    profile: &DeviceProfile,
    family: Family,
    index: usize,
    source_linked_override: Option<bool>,
    force_linked_pair: Option<usize>,
    mut cell: F,
) -> Option<(f32, f32)>
where
    D: RmeDevice,
    F: FnMut(Destination) -> Option<(f32, f32)>,
{
    if family == Family::Input && device.settings().listen_channel == Some(index) {
        return None;
    }
    // `cell_helper_a` scans only the output pairs the presence row declares.
    // The row follows the device layout, which follows the sample rate: the
    // UCX scans nine pairs at 1x, seven at 2x and six at 4x.
    let pairs =
        crate::mixer_profile::main_display_pairs(profile, device.settings().sample_rate);
    let order = device.output_display_order();
    let source_linked = source_linked_override.unwrap_or_else(|| match family {
        Family::Input => device.input_pair_linked(index / 2),
        Family::Playback => device.playback_linked(index / 2),
        Family::Output => false,
    });
    let mut max_level = -65.0;
    let mut pan_sum = 0.0;
    let mut pan_hits = 0usize;
    for output_pair in 0..pairs.min(device.output_pair_count()) {
        // An odd-addressed output split leaves the even member's link leaf
        // stale during the derivation: the written pair scans as linked.
        let output_linked = force_linked_pair == Some(output_pair)
            || device.output_linked(output_pair);
        let sides: &[usize] = if output_linked { &[0] } else { &[0, 1] };
        let display_pair = order
            .iter()
            .position(|&candidate| candidate == output_pair)
            .unwrap_or(output_pair);
        for &side in sides {
            let Some(output) = device.outputs().get(output_pair * 2 + side) else {
                continue;
            };
            if output.no_trim {
                continue;
            }
            let Some(destination) = profile
                .output_display_order
                .get(display_pair * 2 + side)
                .copied()
            else {
                continue;
            };
            let Some((level, pan)) = cell(Destination::Output(destination)) else {
                continue;
            };
            // `cell_helper_a` reads the cell level leaf directly, including
            // the +6.02 dB pair-sum offset that a link normalisation stores.
            if level <= -200.0 {
                continue;
            }
            if max_level <= level {
                max_level = level;
            }
            if output_linked || source_linked {
                pan_sum += pan;
                pan_hits += 1;
            }
        }
    }
    let pan = if pan_hits > 0 {
        pan_sum / pan_hits as f32
    } else {
        0.0
    };
    Some((max_level, pan))
}

fn project_main_cells<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        for index in 0..count {
            let Some(source) = family_id(profile, family, index) else {
                continue;
            };
            let Some((level, pan)) = main_display(device, profile, family, index, None, None, |destination| {
                let cell = state
                    .cells
                    .get(&(Source::Channel(source), destination))?;
                let level = match &cell.level.value {
                    Value::Number(level) => *level,
                    _ => return None,
                };
                let pan = match &cell.pan.value {
                    Value::Number(pan) => *pan,
                    _ => return None,
                };
                Some((level, pan))
            }) else {
                continue;
            };
            insert_cell(
                state,
                profile,
                source,
                Destination::Main,
                level,
                pan,
                false,
                true,
            );
        }
    }
}

fn insert_cell(
    state: &mut MixerState,
    profile: &DeviceProfile,
    source: ChannelId,
    destination: Destination,
    level: f32,
    pan: f32,
    solo: bool,
    derived: bool,
) {
    let derived_meta = ValueMeta::new(
        Authority::Derived,
        Sync::InSync,
        Storage::MirroredCache,
        Persistence::Never,
    );
    let cell_meta = |field: FieldId| {
        if derived {
            derived_meta
        } else {
            let authority = cell_authority(profile, field);
            let sync = if matches!(authority, Authority::Host) {
                Sync::InSync
            } else {
                Sync::Reported
            };
            ValueMeta::new(
                authority,
                sync,
                Storage::Primary,
                Persistence::Snapshot,
            )
        }
    };
    let flags = CellFlags::from_bits(if solo { CellFlags::SOLO } else { 0 });
    state.cells.insert(
        (Source::Channel(source), destination),
        CellState {
            level: FieldValue {
                value: Value::Number(level),
                meta: cell_meta(FieldId::CellLevel),
            },
            pan: FieldValue {
                value: Value::Number(pan),
                meta: cell_meta(FieldId::CellPan),
            },
            flags: FieldValue {
                value: Value::Flags(flags),
                meta: cell_meta(FieldId::CellFlags),
            },
        },
    );
}

/// The current version of the default baseline used by the sparse document.
pub const DEFAULTS_VERSION: u32 = 2;

/// The default value of one projected channel field.
///
/// `None` means the field has no stable default, so the sparse document always
/// stores it.
pub fn channel_default(family: Family, field: FieldId) -> Option<Value> {
    if STATUS_FIELDS.contains(&field) {
        return None;
    }
    let spec = REGISTRY.iter().find(|spec| spec.id == field)?;
    if !spec.scopes.contains(&Scope::Channel) || !spec.families.contains(&family) {
        return None;
    }
    match field {
        FieldId::Label => return Some(Value::Text(String::new())),
        // The factory link depends on the profile and configuration.
        FieldId::Link => return None,
        _ => {}
    }
    let property = remote_map::channel_property(family, field)?;
    let reset_family = match family {
        Family::Input => reset_defaults::Family::Input,
        Family::Playback => reset_defaults::Family::Playback,
        Family::Output => reset_defaults::Family::Output,
    };
    let number = reset_defaults::scalar_default(reset_family, property)?;
    Some(match spec.kind {
        FieldKind::Bool => Value::Bool(number != 0.0),
        FieldKind::Label => Value::Text(String::new()),
        _ => Value::Number(number),
    })
}

/// Every projected field of one family at its default value.
fn default_channel_state(profile: &DeviceProfile, family: Family) -> ChannelState {
    let mut fields = BTreeMap::new();
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&family)
    }) {
        let authority = channel_authority(profile, family, spec.id);
        if matches!(authority, Authority::None) {
            continue;
        }
        let Some(value) = channel_default(family, spec.id) else {
            continue;
        };
        fields.insert(
            spec.id,
            FieldValue {
                value,
                meta: meta_for(spec, authority),
            },
        );
    }
    ChannelState { fields }
}

/// The structural default of a non-Main cell.
fn default_cell_state() -> CellState {
    let meta = ValueMeta::new(
        Authority::Device,
        Sync::Reported,
        Storage::Primary,
        Persistence::Snapshot,
    );
    CellState {
        level: FieldValue {
            value: Value::Number(SILENCE_DB),
            meta,
        },
        pan: FieldValue {
            value: Value::Number(0.0),
            meta,
        },
        flags: FieldValue {
            value: Value::Flags(CellFlags::from_bits(0)),
            meta,
        },
    }
}

/// Whether a non-Main cell carries the structural default.
pub fn cell_is_default(cell: &CellState) -> bool {
    matches!(&cell.level.value, Value::Number(level) if *level == SILENCE_DB)
        && matches!(&cell.pan.value, Value::Number(pan) if *pan == 0.0)
        && matches!(&cell.flags.value, Value::Flags(flags) if flags.bits() == 0)
}

/// Fill every channel field and non-Main cell a sparse document omitted with
/// its default.
pub fn materialize<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        let defaults = default_channel_state(profile, family);
        for index in 0..count {
            let Some(id) = family_id(profile, family, index) else {
                continue;
            };
            let channel = state.channels.entry(id).or_default();
            for (field, value) in &defaults.fields {
                // A hazard field is never materialized from a profile
                // default.  A sparse document stores it explicitly.
                if crate::mixer_model::hazard(*field) != crate::mixer_model::Hazard::None {
                    continue;
                }
                channel.fields.entry(*field).or_insert_with(|| value.clone());
            }
        }
    }
    let defaults = default_channel_state(profile, Family::Output);
    for index in 0..device.outputs().len() {
        let Some(id) = output_id(device, profile, index) else {
            continue;
        };
        let channel = state.channels.entry(id).or_default();
        for (field, value) in &defaults.fields {
            if crate::mixer_model::hazard(*field) != crate::mixer_model::Hazard::None {
                continue;
            }
            channel.fields.entry(*field).or_insert_with(|| value.clone());
        }
    }

    let cell = default_cell_state();
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        for index in 0..count {
            let Some(source) = family_id(profile, family, index) else {
                continue;
            };
            let source = Source::Channel(source);
            for destination in &profile.output_display_order {
                state
                    .cells
                    .entry((source, Destination::Output(*destination)))
                    .or_insert_with(|| cell.clone());
            }
            state
                .cells
                .entry((source, Destination::Main))
                .or_insert_with(|| cell.clone());
        }
    }
}

/// The factory Main Out pair of a device, in internal pair order.
///
/// The factory value is a display channel.  Main Out is always assigned, so
/// this is the fallback when a stored state carries no Main assignment.
pub fn factory_main_pair<D: RmeDevice>(device: &D) -> Option<usize> {
    let channel = device.factory_main_out_channel();
    if channel < 0.0 {
        return None;
    }
    let display = channel.round() as usize;
    let order = device.output_display_order();
    Some(order.get(display / 2).copied().unwrap_or(display / 2))
}

/// Project the Control Room paths and globals the model owns.
///
/// A path assignment is the internal output pair; the serializer converts it
/// to the client's display channel.  The Phones assignments are stored in the
/// device settings as display channels, so the projection converts them to
/// internal pairs here.
pub(crate) fn project_monitor<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    let settings = device.settings();
    let order = device.output_display_order();
    let meta = ValueMeta::new(
        Authority::Host,
        Sync::Reported,
        Storage::Primary,
        Persistence::Device,
    );
    let phones_pair = |slot: usize| -> Option<usize> {
        let channel = match slot {
            0 => settings.phones_out,
            1 => settings.phones_2_out,
            2 => settings.phones_3_out,
            3 => settings.phones_4_out,
            _ => None,
        }?;
        Some(order.get(channel / 2).copied().unwrap_or(channel / 2))
    };
    // The stored assignment is the grounded value only. The factory pair
    // substitutes at serving time (the serializer) and for the level
    // projection below; it must not be persisted as if it were assigned,
    // or a later load replays the fallback as a stored assignment.
    let main = settings
        .main_out
        .or_else(|| factory_main_pair(device));
    let assignment = |path: &PathId| -> Option<usize> {
        match path.kind {
            MonitorPath::Main => settings.main_out,
            MonitorPath::MainB => settings.main_b_out,
            MonitorPath::Phones => phones_pair(path.index as usize),
            MonitorPath::Other => None,
        }
    };

    for spec in &profile.monitor {
        let stored = assignment(&spec.id);
        // The level follows the effective pair: the stored assignment, or
        // the factory pair for an unassigned Main.
        let pair = if spec.id.kind == MonitorPath::Main && stored.is_none() {
            main
        } else {
            stored
        };
        let mut channel = ChannelState::default();
        channel.fields.insert(
            FieldId::MonitorAssignment,
            FieldValue {
                value: Value::Number(stored.map(|pair| pair as f32).unwrap_or(-1.0)),
                meta,
            },
        );
        if let Some(pair) = pair {
            if let Some(output) = device.outputs().get(pair * 2) {
                let output_meta = ValueMeta::new(
                    Authority::Device,
                    Sync::InSync,
                    Storage::Primary,
                    Persistence::Snapshot,
                );
                channel.fields.insert(
                    FieldId::MonitorLevel,
                    FieldValue {
                        value: Value::Number(linear_to_db(output.volume)),
                        meta: output_meta,
                    },
                );
                channel.fields.insert(
                    FieldId::MonitorMute,
                    FieldValue {
                        value: Value::Bool(output.mute),
                        meta: output_meta,
                    },
                );
            }
        }
        state.monitor.paths.insert(spec.id, channel);
    }

    // CueToChannel is a switch 0..4 with 0 = Main Out.  An unset target is
    // the factory default: Main Out.
    let cue_to = settings
        .cue_target
        .or_else(|| {
            let pair = settings.cue_target_pair?;
            if Some(pair) == settings.main_out {
                Some(0)
            } else {
                (0..4)
                    .find(|&slot| phones_pair(slot) == Some(pair))
                    .map(|slot| slot + 1)
            }
        })
        .or(Some(0));
    let mut insert = |field: FieldId, value: Value| {
        state.monitor.global.fields.insert(
            field,
            FieldValue {
                value,
                meta,
            },
        );
    };
    insert(FieldId::DimEnabled, Value::Bool(settings.dim));
    insert(FieldId::DimLevel, Value::Number(settings.dim_amount_db));
    insert(FieldId::RecallLevel, Value::Number(settings.recall_db));
    insert(
        FieldId::TalkbackSource,
        Value::Number(
            settings
                .talk_channel
                .map(|channel| channel as f32)
                .unwrap_or(-1.0),
        ),
    );
    insert(FieldId::TalkbackDim, Value::Number(settings.talkback_dim_db));
    insert(
        FieldId::ListenbackSource,
        Value::Number(
            settings
                .listen_channel
                .map(|channel| channel as f32)
                .unwrap_or(-1.0),
        ),
    );
    insert(
        FieldId::ListenbackDim,
        Value::Number(settings.listenback_dim_db),
    );
    insert(
        FieldId::ExternalInputEnabled,
        Value::Bool(settings.external_input),
    );
    insert(
        FieldId::ExternalInputSource,
        Value::Number(
            settings
                .external_input_channel
                .map(|channel| channel as f32)
                .unwrap_or(-1.0),
        ),
    );
    insert(
        FieldId::ExternalInputGain,
        Value::Number(settings.external_input_gain_db),
    );
    insert(
        FieldId::SpeakerBLink,
        Value::Bool(settings.speaker_b_linked),
    );
    insert(FieldId::SpeakerB, Value::Bool(settings.speaker_b));
    insert(
        FieldId::CueChannel,
        Value::Number(device.cue().map(|channel| channel as f32).unwrap_or(-1.0)),
    );
    insert(
        FieldId::CueTo,
        Value::Number(cue_to.map(|code| code as f32).unwrap_or(-1.0)),
    );
    insert(FieldId::MuteFx, Value::Bool(settings.mute_fx));
    insert(FieldId::Mono, Value::Bool(settings.mono));
    if let Some(on) = device.talkback_active() {
        insert(FieldId::TalkbackEnabled, Value::Bool(on));
    }
    insert(FieldId::PflMode, Value::Bool(settings.pfl_mode));
    insert(FieldId::PflExclusive, Value::Bool(settings.pfl_exclusive));
    // The unit effects are block-3 monitor globals.  A model without FX has
    // no effect block and projects no fields.
    let mut insert_effect = |property: u16, value: f32| {
        let Some(field) = crate::serialize::monitor_field(property) else {
            return;
        };
        let value = if matches!(field, FieldId::ReverbEnabled | FieldId::EchoEnabled) {
            Value::Bool(value >= 0.5)
        } else {
            Value::Number(value)
        };
        insert(field, value);
    };
    if let Some(reverb) = settings.reverb {
        for property in 0x2c..=0x39 {
            if let Some(value) =
                totalcontrol_core::presets::reverb_property(&reverb, property)
            {
                insert_effect(property, value);
            }
        }
    }
    if let Some(echo) = settings.echo {
        for property in 0x3a..=0x40 {
            if let Some(value) = totalcontrol_core::presets::echo_property(&echo, property) {
                insert_effect(property, value);
            }
        }
    }
}

fn project_settings<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    let settings = device.settings();
    let meta = |field: FieldId| {
        let authority = other_authority(profile, field);
        if matches!(authority, Authority::None) {
            return ValueMeta::default();
        }
        let sync = if matches!(authority, Authority::Host) {
            Sync::InSync
        } else {
            Sync::Reported
        };
        ValueMeta::new(authority, sync, Storage::Primary, Persistence::Device)
    };
    state.settings.fields.insert(
        FieldId::SampleRate,
        FieldValue {
            value: Value::Number(settings.sample_rate as f32),
            meta: meta(FieldId::SampleRate),
        },
    );
    if let Some(index) = settings
        .clock_sources
        .iter()
        .position(|source| source == &settings.clock_source)
    {
        state.settings.fields.insert(
            FieldId::ClockSource,
            FieldValue {
                value: Value::Number(index as f32),
                meta: meta(FieldId::ClockSource),
            },
        );
    }
    state.settings.fields.insert(
        FieldId::Pitch,
        FieldValue {
            value: Value::Number(settings.pitch_percent),
            meta: meta(FieldId::Pitch),
        },
    );
    // The input reference is one group on the UC and two groups on the UCX.
    // The other two output references exist on both models.
    let references: &[(FieldId, u16)] = if driver_map::is_uc_profile(profile) {
        &[
            (FieldId::LineInRef, settings.line_in_ref),
            (FieldId::LineOutRef, settings.line_out_ref),
            (FieldId::PhonesRef, settings.phones_ref),
        ]
    } else {
        &[
            (FieldId::LineInRef_58, settings.line_in_ref_58),
            (FieldId::LineOutRef, settings.line_out_ref),
            (FieldId::PhonesRef, settings.phones_ref),
        ]
    };
    for &(field, value) in references {
        state.settings.fields.insert(
            field,
            FieldValue {
                value: Value::Number(value as f32),
                meta: meta(field),
            },
        );
    }
}

pub(crate) fn family_id(
    profile: &DeviceProfile,
    family: Family,
    index: usize,
) -> Option<ChannelId> {
    profile
        .channels
        .iter()
        .filter(|channel| channel.id.family == family)
        .nth(index)
        .map(|channel| channel.id)
}

pub(crate) fn output_id<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    index: usize,
) -> Option<ChannelId> {
    let pair = index / 2;
    let side = index % 2;
    let order = device.output_display_order();
    let display_pair = order
        .iter()
        .position(|&candidate| candidate == pair)
        .unwrap_or(pair);
    profile
        .output_display_order
        .get(display_pair * 2 + side)
        .copied()
        .or_else(|| family_id(profile, Family::Output, index))
}

fn linear_to_db(linear: f32) -> f32 {
    if linear <= 0.0 {
        SILENCE_DB
    } else {
        20.0 * linear.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::core_backend::CoreBackend;
    use crate::mixer_model::Address;
    fn ucx_profile() -> &'static DeviceProfile {
        static PROFILE: std::sync::OnceLock<DeviceProfile> = std::sync::OnceLock::new();
        PROFILE.get_or_init(|| {
            crate::mixer_profile::from_core(totalcontrol_core::profiles::profile(
                totalcontrol_core::profile::ProfileId::UcxIf0,
            ))
        })
    }

    fn uc_profile() -> &'static DeviceProfile {
        static PROFILE: std::sync::OnceLock<DeviceProfile> = std::sync::OnceLock::new();
        PROFILE.get_or_init(|| {
            crate::mixer_profile::from_core(totalcontrol_core::profiles::profile(
                totalcontrol_core::profile::ProfileId::UcPc,
            ))
        })
    }
    use crate::record::{decode_records, value_f32};
    use crate::state_map::channel_key;
    use totalcontrol_core::mock::MockDevice;

    fn first_channel(profile: &DeviceProfile, family: Family) -> ChannelId {
        profile
            .channels
            .iter()
            .find(|channel| channel.id.family == family)
            .map(|channel| channel.id)
            .expect("profile has the family")
    }

    fn expected_value_fields(family: Family, dsp: bool) -> Vec<FieldId> {
        let properties: &[u16] = match family {
            Family::Input => crate::reset_defaults::INPUT_FIELDS,
            Family::Playback => crate::reset_defaults::PLAYBACK_FIELDS,
            Family::Output => crate::reset_defaults::OUTPUT_FIELDS,
        };
        let mut fields: Vec<FieldId> = properties
            .iter()
            .filter(|property| dsp || !(0x0015..=0x002f).contains(*property))
            .filter_map(|property| remote_map::channel_field(family, *property))
            .filter(|field| !STATUS_FIELDS.contains(field))
            .collect();
        fields.push(FieldId::Link);
        fields.push(FieldId::Label);
        if family != Family::Output {
            fields.push(FieldId::ChannelTrim);
        }
        if family == Family::Output {
            fields.extend([
                FieldId::OutputFaderLevel,
                FieldId::OutputFaderBalance,
                FieldId::OutputFaderProperty,
                FieldId::NoTrim,
            ]);
        }
        fields.sort();
        fields.dedup();
        fields
    }

    fn number(state: &MixerState, channel: ChannelId, field: FieldId) -> f32 {
        match &state.channels[&channel].fields[&field].value {
            Value::Number(value) => *value,
            other => panic!("{field:?} is {other:?}, not a number"),
        }
    }

    fn boolean(state: &MixerState, channel: ChannelId, field: FieldId) -> bool {
        match &state.channels[&channel].fields[&field].value {
            Value::Bool(value) => *value,
            other => panic!("{field:?} is {other:?}, not a bool"),
        }
    }

    fn close(left: f32, right: f32) -> bool {
        (left - right).abs() < 1e-4
    }

    fn text(state: &MixerState, channel: ChannelId, field: FieldId) -> String {
        match &state.channels[&channel].fields[&field].value {
            Value::Text(value) => value.clone(),
            other => panic!("{field:?} is {other:?}, not text"),
        }
    }

    fn display_channel(profile: &DeviceProfile, id: ChannelId) -> u8 {
        profile
            .output_display_order
            .iter()
            .position(|candidate| *candidate == id)
            .expect("profile output row has the channel") as u8
    }

    #[test]
    fn the_projection_covers_every_served_value_field() {
        for (device, profile) in [
            (MockDevice::open_ucx().expect("mock opens"), ucx_profile()),
            (MockDevice::open_uc().expect("mock opens"), uc_profile()),
        ] {
            let state = project(&device, profile);
            for channel in &profile.channels {
                let projected = state
                    .channels
                    .get(&channel.id)
                    .unwrap_or_else(|| panic!("{} is not projected", channel.name));
                for field in expected_value_fields(channel.id.family, profile.dsp) {
                    assert!(
                        projected.fields.contains_key(&field),
                        "{} / {:?} is missing {:?}",
                        device.model_name(),
                        channel.name,
                        field
                    );
                }
                for (field, value) in &projected.fields {
                    assert!(
                        Address::Channel {
                            channel: channel.id,
                            field: *field,
                        }
                        .is_valid(),
                        "{} / {:?} has an invalid address for {:?}",
                        device.model_name(),
                        channel.name,
                        field
                    );
                    assert!(
                        value.meta.is_legal(),
                        "{} / {:?} has illegal metadata for {:?}",
                        device.model_name(),
                        channel.name,
                        field
                    );
                }
            }
        }
    }

    #[test]
    fn the_projection_follows_the_profile_dsp_presence() {
        let ucx = project(&MockDevice::open_ucx().expect("mock opens"), ucx_profile());
        let uc = project(&MockDevice::open_uc().expect("mock opens"), uc_profile());
        let ucx_input = first_channel(ucx_profile(), Family::Input);
        let uc_input = first_channel(uc_profile(), Family::Input);
        assert!(ucx.channels[&ucx_input]
            .fields
            .contains_key(&FieldId::EqEnabled));
        assert!(!uc.channels[&uc_input]
            .fields
            .contains_key(&FieldId::EqEnabled));
    }

    #[test]
    fn the_projection_keeps_family_specific_field_meanings() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].gain = Some(21);
        device.playbacks_mut()[0].fx_send_db = -4.0;
        device.outputs_mut()[output_pair * 2].volume = 0.5;
        let state = project(&device, ucx_profile());
        let input = first_channel(ucx_profile(), Family::Input);
        let playback = first_channel(ucx_profile(), Family::Playback);
        let output = first_channel(ucx_profile(), Family::Output);
        assert_eq!(number(&state, input, FieldId::PreampGain), 21.0);
        assert_eq!(number(&state, playback, FieldId::FxSend), -4.0);
        assert!(!state.channels[&playback]
            .fields
            .contains_key(&FieldId::ChannelGain));
        assert!(close(
            number(&state, output, FieldId::OutputFaderLevel),
            linear_to_db(0.5)
        ));
    }

    #[test]
    fn the_projection_keeps_hidden_pair_values() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, true)
            .expect("link input pair");
        device.inputs_mut()[1].gain = Some(17);
        device.inputs_mut()[1].phase = true;
        let state = project(&device, ucx_profile());
        let odd = ucx_profile()
            .channels
            .iter()
            .filter(|channel| channel.id.family == Family::Input)
            .nth(1)
            .expect("second input")
            .id;
        assert!(boolean(&state, odd, FieldId::Link));
        assert_eq!(number(&state, odd, FieldId::PreampGain), 17.0);
        assert!(boolean(&state, odd, FieldId::Phase));
    }

    #[test]
    fn the_projection_reads_settings() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.settings_mut().sample_rate = 96_000;
        device.settings_mut().clock_source = "Word Clock".into();
        device.settings_mut().pitch_percent = 1.5;

        let state = project(&device, ucx_profile());
        match &state.settings.fields[&FieldId::SampleRate].value {
            Value::Number(rate) => assert_eq!(*rate, 96_000.0),
            other => panic!("sample rate is {other:?}"),
        }
        match &state.settings.fields[&FieldId::ClockSource].value {
            Value::Number(index) => assert_eq!(*index, 3.0),
            other => panic!("clock source is {other:?}"),
        }
        match &state.settings.fields[&FieldId::Pitch].value {
            Value::Number(pitch) => assert!(close(*pitch, 1.5)),
            other => panic!("pitch is {other:?}"),
        }
    }

    #[test]
    fn the_projection_does_not_conflate_the_output_strip_leaf() {
        let state = project(&MockDevice::open_ucx().expect("mock opens"), ucx_profile());
        for channel in ucx_profile()
            .channels
            .iter()
            .filter(|channel| channel.id.family == Family::Output)
        {
            let fields = &state.channels[&channel.id].fields;
            assert!(!fields.contains_key(&FieldId::OutputStripLevel));
            assert!(!fields.contains_key(&FieldId::OutputStripBalance));
            assert!(fields.contains_key(&FieldId::OutputFaderLevel));
        }
    }

    #[test]
    fn the_projection_expands_a_linked_destination_cell() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].volumes[output_pair] = 0.5;
        device.inputs_mut()[0].pans[output_pair] = 25;
        device
            .set_solo_at(DeviceChannelId::Input(0), output_pair, true)
            .expect("solo input");
        let state = project(&device, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        for destination in [ucx_profile().output_display_order[0], ucx_profile().output_display_order[1]] {
            let cell = &state.cells[&(Source::Channel(source), Destination::Output(destination))];
            match &cell.level.value {
                Value::Number(level) => assert!(close(*level, linear_to_db(0.5))),
                other => panic!("cell level is {other:?}"),
            }
            match &cell.pan.value {
                Value::Number(pan) => assert!(close(*pan, 0.25)),
                other => panic!("cell pan is {other:?}"),
            }
            match &cell.flags.value {
                Value::Flags(flags) => assert!(flags.solo()),
                other => panic!("cell flags are {other:?}"),
            }
        }
    }

    #[test]
    fn the_projection_reads_mono_cells_into_a_split_destination() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].volumes[output_pair] = 0.5;
        device.inputs_mut()[0].pans[output_pair] = 0;
        device
            .set_output_linked(output_pair, false)
            .expect("split output pair");
        let state = project(&device, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        let expected = linear_to_db(0.5 * std::f32::consts::FRAC_1_SQRT_2);
        for destination in [ucx_profile().output_display_order[0], ucx_profile().output_display_order[1]] {
            let cell = &state.cells[&(Source::Channel(source), Destination::Output(destination))];
            match &cell.level.value {
                Value::Number(level) => assert!(close(*level, expected)),
                other => panic!("cell level is {other:?}"),
            }
            match &cell.pan.value {
                Value::Number(pan) => assert!(close(*pan, 0.0)),
                other => panic!("cell pan is {other:?}"),
            }
        }
    }

    #[test]
    fn the_projected_hardware_cells_match_the_served_cell_records() {
        use crate::record::{decode_records, value_f32};
        use crate::state_map::cell_key;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].volumes[output_pair] = 0.5;
        device.inputs_mut()[0].pans[output_pair] = 25;
        device
            .set_output_linked(output_pair, false)
            .expect("split output pair");
        let state = project(&device, ucx_profile());
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&crate::serialize::serialize(&device))
                .into_iter()
                .collect();
        let source = first_channel(ucx_profile(), Family::Input);
        for (field, destination) in [(0u8, 2u8), (1, 3)] {
            let key = cell_key(0, destination, field, 0);
            let served = value_f32(&records[&key]);
            let cell = &state.cells[&(
                Source::Channel(source),
                Destination::Output(ucx_profile().output_display_order[(destination - 2) as usize]),
            )];
            let projected = match field {
                0 => match &cell.level.value {
                    Value::Number(value) => *value,
                    other => panic!("level is {other:?}"),
                },
                1 => match &cell.pan.value {
                    Value::Number(value) => *value,
                    other => panic!("pan is {other:?}"),
                },
                _ => unreachable!(),
            };
            assert!(
                close(projected, served),
                "field {field} destination {destination}: {projected} != {served}"
            );
        }
    }

    #[test]
    fn the_projected_hardware_cells_match_every_served_cell_record() {
        use crate::record::{decode_records, value_f32};
        use crate::state_map::cell_source_block;

        let mut devices = Vec::new();

        let mut linked = MockDevice::open_ucx().expect("mock opens");
        linked.inputs_mut()[0].volumes[0] = 0.5;
        linked.inputs_mut()[0].pans[0] = 25;
        devices.push(linked);

        let mut split_source = MockDevice::open_ucx().expect("mock opens");
        split_source.inputs_mut()[0].volumes[0] = 0.5;
        split_source.inputs_mut()[0].pans[0] = 25;
        split_source
            .set_input_pair_linked(0, false)
            .expect("split input");
        split_source
            .set_output_linked(0, false)
            .expect("split output");
        devices.push(split_source);

        let mut split_destination = MockDevice::open_ucx().expect("mock opens");
        split_destination.inputs_mut()[0].volumes[0] = 0.5;
        split_destination
            .set_output_linked(0, false)
            .expect("split output");
        devices.push(split_destination);

        let mut playback = MockDevice::open_ucx().expect("mock opens");
        playback.playbacks_mut()[0].volumes[0] = 0.5;
        playback.playbacks_mut()[0].pans[0] = -25;
        playback
            .set_playback_linked(0, false)
            .expect("split playback");
        playback
            .set_output_linked(1, false)
            .expect("split output");
        devices.push(playback);

        for device in devices {
            let state = project(&device, ucx_profile());
            let mut compared = 0;
            for (key, value) in decode_records(&crate::serialize::serialize(&device)) {
                let Some(block) = cell_source_block(&key) else {
                    continue;
                };
                let field = key[0];
                let destination = key[1];
                let source = key[2];
                if field > 2 || destination < 2 {
                    continue;
                }
                let family = match block {
                    0 => Family::Input,
                    1 => Family::Playback,
                    _ => continue,
                };
                let source = family_id(ucx_profile(), family, source as usize).expect("source");
                let destination = ucx_profile().output_display_order[(destination - 2) as usize];
                let cell = &state.cells[&(
                    Source::Channel(source),
                    Destination::Output(destination),
                )];
                let projected = match field {
                    0 => match &cell.level.value {
                        Value::Number(value) => *value,
                        other => panic!("level is {other:?}"),
                    },
                    1 => match &cell.pan.value {
                        Value::Number(value) => *value,
                        other => panic!("pan is {other:?}"),
                    },
                    2 => match &cell.flags.value {
                        Value::Flags(flags) => flags.bits() as f32,
                        other => panic!("flags are {other:?}"),
                    },
                    _ => unreachable!(),
                };
                assert!(
                    close(projected, value_f32(&value)),
                    "block {block} source {source:?} destination {destination:?} field {field}: {projected} != {}",
                    value_f32(&value)
                );
                compared += 1;
            }
            assert!(compared > 0, "{} produced no hardware cells", device.model_name());
        }
    }

    #[test]
    fn the_projection_mirrors_a_linked_source_pair() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].volumes[output_pair] = 0.5;
        device
            .set_output_linked(output_pair, false)
            .expect("split output pair");
        let state = project(&device, ucx_profile());
        let even = first_channel(ucx_profile(), Family::Input);
        let odd = ucx_profile()
            .channels
            .iter()
            .filter(|channel| channel.id.family == Family::Input)
            .nth(1)
            .expect("second input")
            .id;
        for (destination, expected_pan) in [
            (ucx_profile().output_display_order[0], -1.0),
            (ucx_profile().output_display_order[1], 1.0),
        ] {
            let even_cell = &state.cells[&(Source::Channel(even), Destination::Output(destination))];
            let odd_cell = &state.cells[&(Source::Channel(odd), Destination::Output(destination))];
            match &even_cell.level.value {
                Value::Number(level) => {
                    assert!(close(*level, linear_to_db(0.5) + 6.02));
                }
                other => panic!("even level is {other:?}"),
            }
            match &even_cell.pan.value {
                Value::Number(pan) => assert!(close(*pan, expected_pan)),
                other => panic!("even pan is {other:?}"),
            }
            assert_eq!(odd_cell.level.value, even_cell.level.value);
            assert_eq!(odd_cell.pan.value, even_cell.pan.value);
            assert_eq!(odd_cell.flags.value, even_cell.flags.value);
        }
    }

    #[test]
    fn the_projection_derives_the_main_display() {
        let mut linked = MockDevice::open_ucx().expect("mock opens");
        linked
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        linked.inputs_mut()[0].volumes[0] = 0.5;
        linked.inputs_mut()[0].pans[0] = 50;
        let state = project(&linked, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => assert!(close(*level, linear_to_db(0.5))),
            other => panic!("main level is {other:?}"),
        }
        match &main.pan.value {
            Value::Number(pan) => assert!(close(*pan, 0.5)),
            other => panic!("main pan is {other:?}"),
        }
        match &main.level.meta.authority {
            Authority::Derived => {}
            other => panic!("main authority is {other:?}"),
        }

        let mut split = MockDevice::open_ucx().expect("mock opens");
        split
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        split.inputs_mut()[0].volumes[0] = 0.5;
        split.inputs_mut()[0].pans[0] = 0;
        split
            .set_output_linked(0, false)
            .expect("split output pair");
        let state = project(&split, ucx_profile());
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => {
                assert!(close(
                    *level,
                    linear_to_db(0.5 * std::f32::consts::FRAC_1_SQRT_2)
                ));
            }
            other => panic!("split main level is {other:?}"),
        }
        match &main.pan.value {
            Value::Number(pan) => assert!(close(*pan, 0.0)),
            other => panic!("split main pan is {other:?}"),
        }
    }

    #[test]
    fn the_projection_leaves_the_listen_input_main_display_unknown() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.settings_mut().listen_channel = Some(0);
        let state = project(&device, ucx_profile());
        let input = first_channel(ucx_profile(), Family::Input);
        let playback = first_channel(ucx_profile(), Family::Playback);
        assert!(!state
            .cells
            .contains_key(&(Source::Channel(input), Destination::Main)));
        assert!(state.cells.contains_key(&(
            Source::Channel(input),
            Destination::Output(ucx_profile().output_display_order[0])
        )));
        assert!(state
            .cells
            .contains_key(&(Source::Channel(playback), Destination::Main)));
    }

    #[test]
    fn the_projection_skips_no_trim_destinations_in_the_main_display() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        let output_pair = device.output_display_order()[0];
        device.inputs_mut()[0].volumes[output_pair] = 0.5;
        device.inputs_mut()[0].pans[output_pair] = 0;
        device.outputs_mut()[output_pair * 2].no_trim = true;
        let state = project(&device, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        let output = first_channel(ucx_profile(), Family::Output);
        assert!(boolean(&state, output, FieldId::NoTrim));
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => assert!(close(*level, -65.0)),
            other => panic!("main level is {other:?}"),
        }
        let cell = &state.cells[&(
            Source::Channel(source),
            Destination::Output(ucx_profile().output_display_order[0]),
        )];
        match &cell.level.value {
            Value::Number(level) => assert!(close(*level, linear_to_db(0.5))),
            other => panic!("hardware level is {other:?}"),
        }
    }

    #[test]
    fn the_projection_stores_the_user_label_only() {
        // The UC keeps its output array in display order, so the factory
        // names line up with the profile row without the UCX pair mapping.
        let mut device = MockDevice::open_uc().expect("mock opens");
        let input = first_channel(uc_profile(), Family::Input);
        let playback = first_channel(uc_profile(), Family::Playback);
        let output = first_channel(uc_profile(), Family::Output);

        let state = project(&device, uc_profile());
        assert_eq!(text(&state, input, FieldId::Label), "");
        assert_eq!(text(&state, playback, FieldId::Label), "");
        assert_eq!(text(&state, output, FieldId::Label), "");

        device.inputs_mut()[0].name = "Vocal".into();
        device.playbacks_mut()[0].name = "PCM Drums".into();
        device.outputs_mut()[0].name = "OUT Monitors".into();
        let state = project(&device, uc_profile());
        assert_eq!(text(&state, input, FieldId::Label), "Vocal");
        assert_eq!(text(&state, playback, FieldId::Label), "PCM Drums");
        assert_eq!(text(&state, output, FieldId::Label), "OUT Monitors");
    }

    #[test]
    fn the_projection_owns_no_trim_as_host_state() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.outputs_mut()[0].no_trim = true;
        let output = output_id(&device, ucx_profile(), 0).expect("output id");
        let display = display_channel(ucx_profile(), output);
        let state = project(&device, ucx_profile());

        assert!(boolean(&state, output, FieldId::NoTrim));
        let meta = &state.channels[&output].fields[&FieldId::NoTrim].meta;
        assert_eq!(meta.authority, Authority::Host);
        assert_eq!(meta.persistence, Persistence::Snapshot);

        // The served 0x0012 record still comes from the seed/status path.
        let backend = CoreBackend::new(device);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let key = channel_key(2, display, 0x0012, 0);
        assert_eq!(value_f32(&records[&key]), 0.0);
    }

    #[test]
    fn the_projection_does_not_claim_status_or_static_fields() {
        for (device, profile) in [
            (MockDevice::open_ucx().expect("mock opens"), ucx_profile()),
            (MockDevice::open_uc().expect("mock opens"), uc_profile()),
        ] {
            let state = project(&device, profile);
            for channel in &profile.channels {
                let projected = &state.channels[&channel.id];
                for field in STATUS_FIELDS {
                    assert!(
                        !projected.fields.contains_key(field),
                        "{} / {} projects status field {field:?}",
                        device.model_name(),
                        channel.name
                    );
                }
            }
        }
        let state = project(&MockDevice::open_ucx().expect("mock opens"), ucx_profile());
        let output = first_channel(ucx_profile(), Family::Output);
        assert!(state.channels[&output]
            .fields
            .contains_key(&FieldId::NoTrim));
    }

    #[test]
    fn serving_keeps_the_status_records() {
        let backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let families: [(u8, &[u16]); 3] = [
            (0, &[0x0006, 0x000c, 0x0012, 0x0013, 0x0030, 0x0032]),
            (
                1,
                &[0x0005, 0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0014, 0x0030],
            ),
            (
                2,
                &[0x0005, 0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0014, 0x0030],
            ),
        ];
        for (block, properties) in families {
            for property in properties {
                assert!(
                    records.contains_key(&channel_key(block, 0, *property, 0)),
                    "status record {block}/{property:#06x} is missing from the served state"
                );
            }
        }
    }

    #[test]
    fn the_projection_marks_channel_authority_from_the_driver_map() {
        for (device, profile) in [
            (MockDevice::open_ucx().expect("mock opens"), ucx_profile()),
            (MockDevice::open_uc().expect("mock opens"), uc_profile()),
        ] {
            let state = project(&device, profile);
            for (id, channel) in &state.channels {
                for (field, value) in &channel.fields {
                    let expected = channel_authority(profile, id.family, *field);
                    assert_eq!(
                        value.meta.authority,
                        expected,
                        "{} / {:?} / {field:?}",
                        device.model_name(),
                        id,
                    );
                    assert!(value.meta.is_legal());
                }
            }
        }

        let ucx = project(&MockDevice::open_ucx().expect("mock opens"), ucx_profile());
        let input = first_channel(ucx_profile(), Family::Input);
        let playback = first_channel(ucx_profile(), Family::Playback);
        let output = first_channel(ucx_profile(), Family::Output);
        assert_eq!(
            ucx.channels[&input].fields[&FieldId::PreampGain].meta.authority,
            Authority::Device
        );
        assert_eq!(
            ucx.channels[&input].fields[&FieldId::Pfl].meta.authority,
            Authority::Host
        );
        assert_eq!(
            ucx.channels[&input].fields[&FieldId::Record].meta.authority,
            Authority::Device
        );
        assert_eq!(
            ucx.channels[&input].fields[&FieldId::FxReturn].meta.authority,
            Authority::Host
        );
        assert_eq!(
            ucx.channels[&playback].fields[&FieldId::Link].meta.authority,
            Authority::Host
        );
        assert_eq!(
            ucx.channels[&output].fields[&FieldId::MsCoding].meta.authority,
            Authority::Host
        );

        let uc = project(&MockDevice::open_uc().expect("mock opens"), uc_profile());
        let input = first_channel(uc_profile(), Family::Input);
        assert_eq!(
            uc.channels[&input].fields[&FieldId::Mute].meta.authority,
            Authority::Host
        );
        assert_eq!(
            uc.channels[&input].fields[&FieldId::Phase].meta.authority,
            Authority::Device
        );
    }

    #[test]
    fn the_projection_marks_cell_authority_from_the_driver_map() {
        let mut ucx = MockDevice::open_ucx().expect("mock opens");
        ucx.set_input_pair_linked(0, false).expect("split input");
        ucx.set_output_linked(0, false).expect("split output");
        let ucx_state = project(&ucx, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        let destination = Destination::Output(ucx_profile().output_display_order[0]);
        let cell = &ucx_state.cells[&(Source::Channel(source), destination)];
        assert_eq!(cell.level.meta.authority, Authority::Device);
        assert_eq!(cell.flags.meta.authority, Authority::Device);

        let mut uc = MockDevice::open_uc().expect("mock opens");
        uc.set_input_pair_linked(0, false).expect("split input");
        uc.set_output_linked(0, false).expect("split output");
        let uc_state = project(&uc, uc_profile());
        let source = first_channel(uc_profile(), Family::Input);
        let destination = Destination::Output(uc_profile().output_display_order[0]);
        let cell = &uc_state.cells[&(Source::Channel(source), destination)];
        assert_eq!(cell.level.meta.authority, Authority::Device);
        assert_eq!(cell.flags.meta.authority, Authority::Host);
    }

    #[test]
    fn the_projection_marks_the_uc_sample_rate_as_host_state() {
        let ucx = project(&MockDevice::open_ucx().expect("mock opens"), ucx_profile());
        let uc = project(&MockDevice::open_uc().expect("mock opens"), uc_profile());
        assert_eq!(
            ucx.settings.fields[&FieldId::SampleRate].meta.authority,
            Authority::Device
        );
        assert_eq!(
            uc.settings.fields[&FieldId::SampleRate].meta.authority,
            Authority::Host
        );
    }

    #[test]
    fn the_uc_projection_derives_the_main_display() {
        let mut linked = MockDevice::open_uc().expect("mock opens");
        linked
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        linked.inputs_mut()[0].volumes[0] = 0.5;
        linked.inputs_mut()[0].pans[0] = 50;
        let state = project(&linked, uc_profile());
        let source = first_channel(uc_profile(), Family::Input);
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => assert!(close(*level, linear_to_db(0.5))),
            other => panic!("main level is {other:?}"),
        }
        match &main.pan.value {
            Value::Number(pan) => assert!(close(*pan, 0.5)),
            other => panic!("main pan is {other:?}"),
        }

        let mut split = MockDevice::open_uc().expect("mock opens");
        split
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        split.inputs_mut()[0].volumes[0] = 0.5;
        split.inputs_mut()[0].pans[0] = 0;
        split.set_output_linked(0, false).expect("split output pair");
        let state = project(&split, uc_profile());
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => assert!(close(
                *level,
                linear_to_db(0.5 * std::f32::consts::FRAC_1_SQRT_2)
            )),
            other => panic!("split main level is {other:?}"),
        }
        match &main.pan.value {
            Value::Number(pan) => assert!(close(*pan, 0.0)),
            other => panic!("split main pan is {other:?}"),
        }
    }

    #[test]
    fn the_uc_projected_hardware_cells_match_every_served_cell_record() {
        use crate::record::{decode_records, value_f32};
        use crate::state_map::cell_source_block;

        let mut devices = Vec::new();

        let mut linked = MockDevice::open_uc().expect("mock opens");
        linked.inputs_mut()[0].volumes[0] = 0.5;
        linked.inputs_mut()[0].pans[0] = 25;
        devices.push(linked);

        let mut split = MockDevice::open_uc().expect("mock opens");
        split.inputs_mut()[0].volumes[0] = 0.5;
        split.inputs_mut()[0].pans[0] = 25;
        split
            .set_input_pair_linked(0, false)
            .expect("split input");
        split.set_output_linked(0, false).expect("split output");
        devices.push(split);

        for device in devices {
            let state = project(&device, uc_profile());
            let mut compared = 0;
            for (key, value) in decode_records(&crate::serialize::serialize(&device)) {
                let Some(block) = cell_source_block(&key) else {
                    continue;
                };
                let field = key[0];
                let destination = key[1];
                let source = key[2];
                if field > 2 || destination < 2 {
                    continue;
                }
                let family = match block {
                    0 => Family::Input,
                    1 => Family::Playback,
                    _ => continue,
                };
                let source = family_id(uc_profile(), family, source as usize).expect("source");
                let destination = uc_profile().output_display_order[(destination - 2) as usize];
                let cell = &state.cells[&(
                    Source::Channel(source),
                    Destination::Output(destination),
                )];
                let projected = match field {
                    0 => match &cell.level.value {
                        Value::Number(value) => *value,
                        other => panic!("level is {other:?}"),
                    },
                    1 => match &cell.pan.value {
                        Value::Number(value) => *value,
                        other => panic!("pan is {other:?}"),
                    },
                    2 => match &cell.flags.value {
                        Value::Flags(flags) => flags.bits() as f32,
                        other => panic!("flags are {other:?}"),
                    },
                    _ => unreachable!(),
                };
                assert!(
                    close(projected, value_f32(&value)),
                    "block {block} source {source:?} destination {destination:?} field {field}: {projected} != {}",
                    value_f32(&value)
                );
                compared += 1;
            }
            assert!(compared > 0, "{} produced no hardware cells", device.model_name());
        }
    }

    #[test]
    fn serving_seeds_the_projected_main_display() {
        use crate::record::decode_records;
        use crate::serialize::{BLOCK_SOURCE_INPUT, BLOCK_SOURCE_PLAYBACK};
        use crate::state_map::cell_key;

        for (device, profile) in [
            (MockDevice::open_ucx().expect("mock opens"), ucx_profile()),
            (MockDevice::open_uc().expect("mock opens"), uc_profile()),
        ] {
            let state = project(&device, profile);
            let backend = CoreBackend::new(device);
            let records: std::collections::BTreeMap<_, _> =
                decode_records(&backend.blob()).into_iter().collect();
            let mut compared = 0;
            for (family, count) in [
                (Family::Input, backend.device().inputs().len()),
                (Family::Playback, backend.device().playbacks().len()),
            ] {
                for index in 0..count {
                    let linked = match family {
                        Family::Input => backend.device().input_pair_linked(index / 2),
                        Family::Playback => backend.device().playback_linked(index / 2),
                        Family::Output => false,
                    };
                    if linked && index % 2 == 1 {
                        continue;
                    }
                    let source = family_id(profile, family, index).expect("source id");
                    if let Some(cell) = state
                        .cells
                        .get(&(Source::Channel(source), Destination::Main))
                    {
                        let block = match family {
                            Family::Input => BLOCK_SOURCE_INPUT,
                            Family::Playback => BLOCK_SOURCE_PLAYBACK,
                            Family::Output => continue,
                        };
                        let level = match &cell.level.value {
                            Value::Number(value) => *value,
                            other => panic!("level is {other:?}"),
                        };
                        let pan = match &cell.pan.value {
                            Value::Number(value) => *value,
                            other => panic!("pan is {other:?}"),
                        };
                        let key = cell_key(index as u8, 0, 0, block);
                        assert!(
                            close(value_f32(&records[&key]), level),
                            "{} {family:?} {index} level",
                            backend.device().model_name()
                        );
                        let key = cell_key(index as u8, 0, 1, block);
                        assert!(
                            close(value_f32(&records[&key]), pan),
                            "{} {family:?} {index} pan",
                            backend.device().model_name()
                        );
                        compared += 1;
                    }
                }
            }
            assert!(
                compared > 0,
                "{} has no projected Main rows",
                backend.device().model_name()
            );
        }
    }

    #[test]
    fn serving_keeps_the_factory_main_for_the_listen_input() {
        use crate::record::{decode_records, value_f32};
        use crate::state_map::cell_key;

        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair");
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.settings_mut().listen_channel = Some(0);
        let state = project(&device, ucx_profile());
        let source = first_channel(ucx_profile(), Family::Input);
        assert!(!state
            .cells
            .contains_key(&(Source::Channel(source), Destination::Main)));

        let backend = CoreBackend::new(device);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&backend.blob()).into_iter().collect();
        let key = cell_key(0, 0, 0, 0);
        assert!(close(value_f32(&records[&key]), -65.0));
        let key = cell_key(0, 0, 1, 0);
        assert!(close(value_f32(&records[&key]), 0.0));
    }

    #[test]
    fn main_assignment_stays_unset_without_a_stored_assignment() {
        let device = MockDevice::open_ucx().expect("mock opens");
        assert!(device.settings().main_out.is_none());
        let state = project(&device, ucx_profile());
        let path = &state.monitor.paths[&PathId {
            kind: MonitorPath::Main,
            index: 0,
        }];
        let assignment = path.fields[&FieldId::MonitorAssignment].value.clone();
        // Unknown stays unknown in the stored state; the factory pair
        // substitutes only when serving (see the serializer test) and
        // for the projected level below.
        assert!(matches!(assignment, Value::Number(v) if close(v, -1.0)));
        // The level follows the factory pair (UCX display channel 6 is
        // internal pair 0, the mock's unity output).
        let level = path.fields[&FieldId::MonitorLevel].value.clone();
        assert!(matches!(level, Value::Number(v) if close(v, 0.0)));
    }

    #[test]
    fn an_unset_cue_target_serves_main_out() {
        let device = MockDevice::open_ucx().expect("mock opens");
        assert!(device.settings().cue_target.is_none());
        let state = project(&device, ucx_profile());
        assert!(matches!(
            state.monitor.global.fields[&FieldId::CueTo].value,
            Value::Number(value) if close(value, 0.0)
        ));
    }

    #[test]
    fn the_projection_reads_control_room_globals() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let settings = device.settings_mut();
        settings.dim = true;
        settings.dim_amount_db = -18.0;
        settings.recall_db = -12.0;
        settings.talk_channel = Some(2);
        settings.talkback_dim_db = -24.0;
        settings.listen_channel = Some(1);
        settings.listenback_dim_db = -22.0;
        settings.external_input = true;
        settings.external_input_channel = Some(3);
        settings.external_input_gain_db = -6.0;
        settings.main_out = Some(1);
        settings.main_b_out = Some(4);
        settings.phones_out = Some(6);
        settings.phones_2_out = Some(8);
        settings.speaker_b_linked = true;
        settings.speaker_b = true;
        settings.cue_target = Some(2);
        settings.mute_fx = true;
        settings.mono = true;
        device.set_cue(4, true).expect("cue channel");

        let state = project(&device, ucx_profile());
        let assignment = |kind, index| {
            state.monitor.paths[&PathId { kind, index }].fields
                [&FieldId::MonitorAssignment]
                .value
                .clone()
        };
        // The path stores the internal pair.
        assert!(matches!(assignment(MonitorPath::Main, 0), Value::Number(v) if close(v, 1.0)));
        assert!(matches!(assignment(MonitorPath::MainB, 0), Value::Number(v) if close(v, 4.0)));
        assert!(matches!(assignment(MonitorPath::Phones, 0), Value::Number(v) if close(v, 0.0)));
        assert!(matches!(assignment(MonitorPath::Phones, 1), Value::Number(v) if close(v, 4.0)));
        assert!(matches!(assignment(MonitorPath::Phones, 2), Value::Number(v) if close(v, -1.0)));
        let global = &state.monitor.global.fields;
        assert!(matches!(global[&FieldId::SpeakerBLink].value, Value::Bool(true)));
        assert!(matches!(global[&FieldId::SpeakerB].value, Value::Bool(true)));
        assert!(matches!(global[&FieldId::CueChannel].value, Value::Number(v) if close(v, 4.0)));
        assert!(matches!(global[&FieldId::CueTo].value, Value::Number(v) if close(v, 2.0)));
        assert!(matches!(global[&FieldId::MuteFx].value, Value::Bool(true)));
        assert!(matches!(global[&FieldId::Mono].value, Value::Bool(true)));
        assert!(matches!(global[&FieldId::DimEnabled].value, Value::Bool(true)));
        assert!(matches!(global[&FieldId::DimLevel].value, Value::Number(v) if close(v, -18.0)));
        assert!(matches!(global[&FieldId::RecallLevel].value, Value::Number(v) if close(v, -12.0)));
        assert!(matches!(global[&FieldId::TalkbackSource].value, Value::Number(v) if close(v, 2.0)));
        assert!(matches!(global[&FieldId::TalkbackDim].value, Value::Number(v) if close(v, -24.0)));
        assert!(matches!(global[&FieldId::ListenbackSource].value, Value::Number(v) if close(v, 1.0)));
        assert!(matches!(global[&FieldId::ListenbackDim].value, Value::Number(v) if close(v, -22.0)));
        assert!(matches!(
            global[&FieldId::ExternalInputEnabled].value,
            Value::Bool(true)
        ));
        assert!(matches!(
            global[&FieldId::ExternalInputSource].value,
            Value::Number(v) if close(v, 3.0)
        ));
        assert!(matches!(
            global[&FieldId::ExternalInputGain].value,
            Value::Number(v) if close(v, -6.0)
        ));
    }
}
