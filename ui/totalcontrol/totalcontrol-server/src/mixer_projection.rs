//! Read projection from a live device into the mixer-state model.
//!
//! The projection is read-only. It builds [`MixerState`] from an
//! [`RmeDevice`] and a [`DeviceProfile`]; it does not write the device and it
//! does not replace the served-state path.
//!
//! Channels, hardware matrix cells, the Main display row and settings are
//! projected. Monitor paths are not: the device API has no distinct monitor
//! level or mute, and the Remote monitor mapping is open. Device cell-array row 1
//! has no wire record and is omitted. A value is projected only when the
//! device model carries it; status or static records outside the model stay
//! unset.

#![allow(dead_code)]

use std::collections::BTreeMap;

use totalcontrol_core::channel::{
    ChannelId as DeviceChannelId, InputChannel, OutputChannel, PlaybackChannel,
};
use totalcontrol_core::RmeDevice;

use crate::mixer_model::{
    Authority, CellFlags, CellState, ChannelId, ChannelState, Destination, Family, FieldId,
    FieldKind, FieldSpec, FieldValue, MixerState, Persistence, Scope, SemanticRole, Source,
    Storage, Sync, Value, ValueMeta, REGISTRY,
};
use crate::mixer_profile::DeviceProfile;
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
    project_settings(device, &mut state);
    state
}

fn project_channels<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    for (index, channel) in device.inputs().iter().enumerate() {
        if let Some(id) = family_id(profile, Family::Input, index) {
            state.channels.insert(id, project_input(device, channel, index));
        }
    }
    for (index, channel) in device.playbacks().iter().enumerate() {
        if let Some(id) = family_id(profile, Family::Playback, index) {
            state.channels.insert(id, project_playback(device, channel, index));
        }
    }
    for (index, channel) in device.outputs().iter().enumerate() {
        if let Some(id) = output_id(device, profile, index) {
            state.channels.insert(id, project_output(device, channel, index));
        }
    }
}

fn project_input<D: RmeDevice>(
    device: &D,
    channel: &InputChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Input)
    }) {
        let value = channel_value(
            Family::Input,
            spec,
            &channel.name,
            device.input_pair_linked(index / 2),
            Some(channel.trim),
            |property| reset_defaults::read_input(channel, property),
        );
        if let Some(value) = value {
            fields.insert(
                spec.id,
                FieldValue {
                    value,
                    meta: meta_for(spec),
                },
            );
        }
    }
    ChannelState { fields }
}

fn project_playback<D: RmeDevice>(
    device: &D,
    channel: &PlaybackChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Playback)
    }) {
        let value = channel_value(
            Family::Playback,
            spec,
            &channel.name,
            device.playback_linked(index / 2),
            Some(channel.trim),
            |property| reset_defaults::read_playback(channel, property),
        );
        if let Some(value) = value {
            fields.insert(
                spec.id,
                FieldValue {
                    value,
                    meta: meta_for(spec),
                },
            );
        }
    }
    ChannelState { fields }
}

fn project_output<D: RmeDevice>(
    device: &D,
    channel: &OutputChannel,
    index: usize,
) -> ChannelState {
    let mut fields = BTreeMap::new();
    let side = index % 2;
    for spec in REGISTRY.iter().filter(|spec| {
        spec.scopes.contains(&Scope::Channel) && spec.families.contains(&Family::Output)
    }) {
        let value = match spec.id {
            FieldId::OutputFaderLevel => Some(Value::Number(linear_to_db(channel.volume))),
            FieldId::OutputFaderBalance => Some(Value::Number(channel.balance as f32 / 100.0)),
            FieldId::OutputFaderProperty => Some(Value::Number(0.0)),
            FieldId::NoTrim => Some(Value::Bool(channel.no_trim)),
            FieldId::OutputStripLevel | FieldId::OutputStripBalance => None,
            _ => channel_value(
                Family::Output,
                spec,
                &channel.name,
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
                    meta: meta_for(spec),
                },
            );
        }
    }
    ChannelState { fields }
}

fn channel_value<F>(
    family: Family,
    spec: &FieldSpec,
    name: &str,
    linked: bool,
    trim: Option<f32>,
    read: F,
) -> Option<Value>
where
    F: FnOnce(u16) -> Option<f32>,
{
    match spec.id {
        FieldId::Label => Some(Value::Text(name.to_string())),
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

fn meta_for(spec: &FieldSpec) -> ValueMeta {
    if matches!(spec.id, FieldId::Label | FieldId::ChannelTrim | FieldId::NoTrim) {
        ValueMeta::new(
            Authority::Host,
            Sync::InSync,
            Storage::Primary,
            Persistence::Snapshot,
        )
    } else if matches!(spec.role, SemanticRole::Telemetry) {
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

fn project_main_cells<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &mut MixerState,
) {
    let pairs = profile
        .main_display_pairs
        .unwrap_or_else(|| device.main_display_pairs());
    let order = device.output_display_order();
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        for index in 0..count {
            let Some(source) = family_id(profile, family, index) else {
                continue;
            };
            // cell_helper_a skips the Main-display scan when the input source
            // is the block-3 0x29 Listen channel. The device keeps the old
            // row-0 value; the projection leaves it unknown rather than
            // deriving a value the device did not recompute.
            if family == Family::Input && device.settings().listen_channel == Some(index) {
                continue;
            }
            let source_linked = match family {
                Family::Input => device.input_pair_linked(index / 2),
                Family::Playback => device.playback_linked(index / 2),
                Family::Output => false,
            };
            let mut max_level = -65.0;
            let mut pan_sum = 0.0;
            let mut pan_hits = 0usize;
            for output_pair in 0..pairs.min(device.output_pair_count()) {
                let output_linked = device.output_linked(output_pair);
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
                    let Some(cell) = state.cells.get(&(
                        Source::Channel(source),
                        Destination::Output(destination),
                    )) else {
                        continue;
                    };
                    let level = match &cell.level.value {
                        Value::Number(level) => *level,
                        _ => continue,
                    };
                    if level <= -200.0 {
                        continue;
                    }
                    if max_level <= level {
                        max_level = level;
                    }
                    if output_linked || source_linked {
                        if let Value::Number(pan) = &cell.pan.value {
                            pan_sum += *pan;
                            pan_hits += 1;
                        }
                    }
                }
            }
            let pan = if pan_hits > 0 {
                pan_sum / pan_hits as f32
            } else {
                0.0
            };
            insert_cell(
                state,
                source,
                Destination::Main,
                max_level,
                pan,
                false,
                true,
            );
        }
    }
}

fn insert_cell(
    state: &mut MixerState,
    source: ChannelId,
    destination: Destination,
    level: f32,
    pan: f32,
    solo: bool,
    derived: bool,
) {
    let meta = if derived {
        ValueMeta::new(
            Authority::Derived,
            Sync::InSync,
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
    };
    let flags = CellFlags::from_bits(if solo { CellFlags::SOLO } else { 0 });
    state.cells.insert(
        (Source::Channel(source), destination),
        CellState {
            level: FieldValue {
                value: Value::Number(level),
                meta,
            },
            pan: FieldValue {
                value: Value::Number(pan),
                meta,
            },
            flags: FieldValue {
                value: Value::Flags(flags),
                meta,
            },
        },
    );
}

fn project_settings<D: RmeDevice>(device: &D, state: &mut MixerState) {
    let settings = device.settings();
    let meta = ValueMeta::new(
        Authority::Device,
        Sync::Reported,
        Storage::Primary,
        Persistence::Device,
    );
    state.settings.fields.insert(
        FieldId::SampleRate,
        FieldValue {
            value: Value::Number(settings.sample_rate as f32),
            meta,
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
                meta,
            },
        );
    }
    state.settings.fields.insert(
        FieldId::Pitch,
        FieldValue {
            value: Value::Number(settings.pitch_percent),
            meta,
        },
    );
}

fn family_id(profile: &DeviceProfile, family: Family, index: usize) -> Option<ChannelId> {
    profile
        .channels
        .iter()
        .filter(|channel| channel.id.family == family)
        .nth(index)
        .map(|channel| channel.id)
}

fn output_id<D: RmeDevice>(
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
    use crate::mixer_model::Address;
    use crate::mixer_profile::{UC, UCX};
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

    #[test]
    fn the_projection_covers_every_served_value_field() {
        for (device, profile) in [
            (MockDevice::open_ucx().expect("mock opens"), &UCX),
            (MockDevice::open_uc().expect("mock opens"), &UC),
        ] {
            let state = project(&device, profile);
            for channel in profile.channels {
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
        let ucx = project(&MockDevice::open_ucx().expect("mock opens"), &UCX);
        let uc = project(&MockDevice::open_uc().expect("mock opens"), &UC);
        let ucx_input = first_channel(&UCX, Family::Input);
        let uc_input = first_channel(&UC, Family::Input);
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
        device.inputs_mut()[0].gain = Some(21);
        device.playbacks_mut()[0].gain_value = -4.0;
        device.outputs_mut()[0].volume = 0.5;
        let state = project(&device, &UCX);
        let input = first_channel(&UCX, Family::Input);
        let playback = first_channel(&UCX, Family::Playback);
        let output = first_channel(&UCX, Family::Output);
        assert_eq!(number(&state, input, FieldId::PreampGain), 21.0);
        assert_eq!(number(&state, playback, FieldId::ChannelGain), -4.0);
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
        let state = project(&device, &UCX);
        let odd = UCX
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

        let state = project(&device, &UCX);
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
        let state = project(&MockDevice::open_ucx().expect("mock opens"), &UCX);
        for channel in UCX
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
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.inputs_mut()[0].pans[0] = 25;
        device
            .set_solo_at(DeviceChannelId::Input(0), 0, true)
            .expect("solo input");
        let state = project(&device, &UCX);
        let source = first_channel(&UCX, Family::Input);
        for destination in [UCX.output_display_order[0], UCX.output_display_order[1]] {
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
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.inputs_mut()[0].pans[0] = 0;
        device
            .set_output_linked(0, false)
            .expect("split output pair");
        let state = project(&device, &UCX);
        let source = first_channel(&UCX, Family::Input);
        let expected = linear_to_db(0.5 * std::f32::consts::FRAC_1_SQRT_2);
        for destination in [UCX.output_display_order[0], UCX.output_display_order[1]] {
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
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.inputs_mut()[0].pans[0] = 25;
        device
            .set_output_linked(0, false)
            .expect("split output pair");
        let state = project(&device, &UCX);
        let records: std::collections::BTreeMap<_, _> =
            decode_records(&crate::serialize::serialize(&device))
                .into_iter()
                .collect();
        let source = first_channel(&UCX, Family::Input);
        for (field, destination) in [(0u8, 2u8), (1, 3)] {
            let key = cell_key(0, destination, field, 0);
            let served = value_f32(&records[&key]);
            let cell = &state.cells[&(
                Source::Channel(source),
                Destination::Output(UCX.output_display_order[(destination - 2) as usize]),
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
            let state = project(&device, &UCX);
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
                let source = family_id(&UCX, family, source as usize).expect("source");
                let destination = UCX.output_display_order[(destination - 2) as usize];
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
        device.inputs_mut()[0].volumes[0] = 0.5;
        device
            .set_output_linked(0, false)
            .expect("split output pair");
        let state = project(&device, &UCX);
        let even = first_channel(&UCX, Family::Input);
        let odd = UCX
            .channels
            .iter()
            .filter(|channel| channel.id.family == Family::Input)
            .nth(1)
            .expect("second input")
            .id;
        for (destination, expected_pan) in [
            (UCX.output_display_order[0], -1.0),
            (UCX.output_display_order[1], 1.0),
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
        let state = project(&linked, &UCX);
        let source = first_channel(&UCX, Family::Input);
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
        let state = project(&split, &UCX);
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
        let state = project(&device, &UCX);
        let input = first_channel(&UCX, Family::Input);
        let playback = first_channel(&UCX, Family::Playback);
        assert!(!state
            .cells
            .contains_key(&(Source::Channel(input), Destination::Main)));
        assert!(state.cells.contains_key(&(
            Source::Channel(input),
            Destination::Output(UCX.output_display_order[0])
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
        device.inputs_mut()[0].volumes[0] = 0.5;
        device.inputs_mut()[0].pans[0] = 0;
        device.outputs_mut()[0].no_trim = true;
        let state = project(&device, &UCX);
        let source = first_channel(&UCX, Family::Input);
        let output = first_channel(&UCX, Family::Output);
        assert!(boolean(&state, output, FieldId::NoTrim));
        let main = &state.cells[&(Source::Channel(source), Destination::Main)];
        match &main.level.value {
            Value::Number(level) => assert!(close(*level, -65.0)),
            other => panic!("main level is {other:?}"),
        }
        let cell = &state.cells[&(
            Source::Channel(source),
            Destination::Output(UCX.output_display_order[0]),
        )];
        match &cell.level.value {
            Value::Number(level) => assert!(close(*level, linear_to_db(0.5))),
            other => panic!("hardware level is {other:?}"),
        }
    }

    #[test]
    fn the_monitor_scope_stays_open() {
        let state = project(&MockDevice::open_ucx().expect("mock opens"), &UCX);
        assert!(state.monitor.paths.is_empty());
        assert!(state.monitor.global.fields.is_empty());
    }
}
