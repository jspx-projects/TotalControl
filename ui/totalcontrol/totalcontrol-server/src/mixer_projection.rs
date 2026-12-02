//! Read projection from a live device into the mixer-state model.
//!
//! The projection is read-only. It builds [`MixerState`] from an
//! [`RmeDevice`] and a [`DeviceProfile`]; it does not write the device and it
//! does not replace the served-state path.
//!
//! Channels and settings are projected. Matrix cells and monitor paths are
//! not: the cell link/split law and the monitor mapping are still open. A
//! value is projected only when the device model carries it; status or static
//! records outside the model stay unset.

#![allow(dead_code)]

use std::collections::BTreeMap;

use totalcontrol_core::channel::{InputChannel, OutputChannel, PlaybackChannel};
use totalcontrol_core::RmeDevice;

use crate::mixer_model::{
    Authority, ChannelId, ChannelState, Family, FieldId, FieldKind, FieldSpec, FieldValue,
    MixerState, Persistence, Scope, SemanticRole, Storage, Sync, Value, ValueMeta, REGISTRY,
};
use crate::mixer_profile::DeviceProfile;
use crate::remote_map::{self, RemoteKind};
use crate::reset_defaults;

/// The silence level, in dB.
const SILENCE_DB: f32 = -300.0;

/// Project the live device into the mixer-state model.
pub fn project<D: RmeDevice>(device: &D, profile: &DeviceProfile) -> MixerState {
    let mut state = MixerState::default();
    project_channels(device, profile, &mut state);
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
    if matches!(spec.id, FieldId::Label | FieldId::ChannelTrim) {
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
    fn the_matrix_scope_stays_open() {
        let state = project(&MockDevice::open_ucx().expect("mock opens"), &UCX);
        assert!(state.cells.is_empty());
    }

    #[test]
    fn the_monitor_scope_stays_open() {
        let state = project(&MockDevice::open_ucx().expect("mock opens"), &UCX);
        assert!(state.monitor.paths.is_empty());
        assert!(state.monitor.global.fields.is_empty());
    }
}
