//! The state blob, serialized from the mixer-state projection.
//!
//! Every record is built from a projected [`MixerState`] field through the
//! key rule in [`crate::state_map`], so the server and the client agree on
//! the key without a table.  Status and static leaves that the projection
//! does not own keep their seed/status reader.
//!
//! The mapping covers the channel fields, the channel names, the EQ and
//! dynamics values, the output faders and the mixer cells.  Parameters that
//! the model does not carry, or whose state scale is not established, are
//! listed in [`NOT_SERIALIZED`] and are absent from the blob; the client
//! shows their default.

use totalcontrol_core::{ChannelId, RmeDevice};
#[cfg(test)]
use totalcontrol_core::Dynamics;

use crate::mixer_model::{
    ChannelId as StateChannelId, Destination, Family, FieldId, MixerState, MonitorPath, PathId,
    Source, Value,
};
use crate::mixer_profile::{self, DeviceProfile};
use crate::mixer_projection::{self, family_id, output_id};
use crate::record::{encode_records, f32_value, Record};
use crate::remote_map::{self, hidden_properties, served_properties};
use crate::reset_defaults;
use crate::state_map::{
    cell_key, channel_key, fader_key, BLOCK_INPUT, BLOCK_OUTPUT, BLOCK_PLAYBACK,
};

/// Parameters the model does not carry yet, or whose state scale is open.
///
/// The list is a state-map gap, not a protocol gap.  A record in this list
/// is either a status record that no client control writes, or a control
/// whose state key is not verified yet.  The live state can still carry the
/// record from the seed (`--extra` / the saved state file), so a served
/// device keeps the complete record set.
pub const NOT_SERIALIZED: &[&str] = &[
    "global solo master",
    "output status 0x0005",
    "channel status 0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0014, 0x0030, 0x0032 and 0x0033",
    "output delay and crossfeed status",
    "remaining block 3 static fields",
    "block 5 layout strings",
    "block 3 and 5 status fields",
];

/// Properties shared by the three channel blocks.
const CHANNEL_LINK: u16 = 0x0000;
/// Name properties: four records of four ASCII bytes.
const NAME_PROPERTIES: [u16; 4] = [0x0001, 0x0101, 0x0201, 0x0301];

/// Solo flag in mixer-cell property 2.  The client writes 64 to solo a
/// source and 0 to clear it.
#[cfg(test)]
const SOLO_BIT: f32 = 64.0;

/// Off level of a matrix cell.  The binary constant is `-300.0` at
/// `DAT_1401e6ff8`; the reset matrix clear stores it directly.
pub const CELL_OFF_DB: f32 = -300.0;

/// Off display level of a linked source pair whose destination is split.
/// It is the cell off level plus the split display offset: `-300 + 6.02`.
/// The `6.02` factor is the linear `2.0` display factor at `DAT_1401ca970`;
/// the literal appears at `0x1401cacf0`.
pub const SPLIT_OFF_DB: f32 = CELL_OFF_DB + 6.02;

/// A linear gain as the dB the state record carries.
pub fn linear_to_db(linear: f32) -> f32 {
    if linear <= 0.0 {
        -300.0
    } else {
        20.0 * linear.log10()
    }
}

/// A pan in `-100 … 100` as the `-1 … 1` of the state.
pub fn pan_to_unit(pan: i8) -> f32 {
    (pan as f32 / 100.0).clamp(-1.0, 1.0)
}

fn switch(on: bool) -> [u8; 4] {
    f32_value(if on { 1.0 } else { 0.0 })
}

fn push_name(records: &mut Vec<Record>, block: u8, channel: u8, name: &str) {
    // RME sends the name records empty unless the user renamed the channel;
    // the client then draws its own factory table for the model. Writing our
    // factory names here makes the 2.0 client misread them, so keep the keys
    // and leave the value empty until a user-name store exists.
    let _ = name;
    let name = "";
    let mut bytes = [0u8; 16];
    for (slot, byte) in name.as_bytes().iter().take(15).enumerate() {
        bytes[slot] = *byte;
    }
    for (index, property) in NAME_PROPERTIES.iter().enumerate() {
        let mut value = [0u8; 4];
        value.copy_from_slice(&bytes[index * 4..index * 4 + 4]);
        records.push((channel_key(block, channel, *property, 0), value));
    }
}

/// Whether the state carries the channel strip of one channel.
///
/// A linked pair is one strip on its even base channel; a split pair has one
/// strip per channel.  The hidden side of a linked pair keeps only its mono
/// device values (gain, phase, group mask), as the host serializer's device
/// path does (`totalmix-blocks-decode.c` section 8.6).
fn channel_displayed(linked: bool, channel: usize) -> bool {
    channel % 2 == 0 || !linked
}

/// The stereo-link records of one channel pair.
///
/// The link record belongs to the displayed channel: both channels of a
/// split pair, the even base channel of a linked pair.
fn push_link(records: &mut Vec<Record>, block: u8, pair: usize, linked: bool, channels: usize) {
    let left = pair * 2;
    for channel in [left, left + 1] {
        if channel >= channels || !channel_displayed(linked, channel) {
            continue;
        }
        records.push((
            channel_key(block, channel as u8, CHANNEL_LINK, 0),
            switch(linked),
        ));
    }
}

/// Serialize the mixer-state projection of `device` into one state blob.
pub fn serialize<D: RmeDevice>(device: &D) -> Vec<u8> {
    let profile = &mixer_profile::for_device(device);
    let state = mixer_projection::project(device, profile);
    serialize_state(device, profile, &state)
}

fn value_number(value: &Value) -> Option<f32> {
    match value {
        Value::Bool(on) => Some(if *on { 1.0 } else { 0.0 }),
        Value::Number(number) => Some(*number),
        Value::Text(_) | Value::Flags(_) => None,
    }
}

fn state_number(state: &MixerState, channel: StateChannelId, field: FieldId) -> Option<f32> {
    state
        .channels
        .get(&channel)?
        .fields
        .get(&field)
        .and_then(|value| value_number(&value.value))
}

fn state_text(state: &MixerState, channel: StateChannelId, field: FieldId) -> Option<String> {
    match &state.channels.get(&channel)?.fields.get(&field)?.value {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    }
}

/// The block-3 global Control Room fields the monitor projection carries.
const MONITOR_FIELDS: &[(u16, FieldId)] = &[
    (0x0010, FieldId::SpeakerBLink),
    (0x0017, FieldId::SpeakerB),
    (0x0019, FieldId::CueTo),
    (0x001a, FieldId::DimEnabled),
    (0x001b, FieldId::DimLevel),
    (0x001f, FieldId::RecallLevel),
    (0x0024, FieldId::ExternalInputEnabled),
    (0x0025, FieldId::ExternalInputSource),
    (0x0026, FieldId::ExternalInputGain),
    (0x0027, FieldId::TalkbackEnabled),
    (0x0028, FieldId::TalkbackSource),
    (0x0029, FieldId::ListenbackSource),
    (0x002a, FieldId::TalkbackDim),
    (0x002b, FieldId::ListenbackDim),
    (0x0020, FieldId::MuteFx),
    (0x0022, FieldId::Mono),
    (0x0023, FieldId::PflMode),
    (0x0041, FieldId::PflExclusive),
    (0x2c, FieldId::ReverbEnabled),
    (0x2d, FieldId::ReverbType),
    (0x2e, FieldId::ReverbPreDelay),
    (0x2f, FieldId::ReverbLowCut),
    (0x30, FieldId::ReverbHighCut),
    (0x31, FieldId::ReverbAttack),
    (0x32, FieldId::ReverbHold),
    (0x33, FieldId::ReverbRelease),
    (0x34, FieldId::ReverbRoomScale),
    (0x35, FieldId::ReverbTime),
    (0x36, FieldId::ReverbHighDamp),
    (0x37, FieldId::ReverbSmoothness),
    (0x38, FieldId::ReverbVolume),
    (0x39, FieldId::ReverbWidth),
    (0x3a, FieldId::EchoEnabled),
    (0x3b, FieldId::EchoType),
    (0x3c, FieldId::EchoDelay),
    (0x3d, FieldId::EchoFeedback),
    (0x3e, FieldId::EchoHighCut),
    (0x3f, FieldId::EchoVolume),
    (0x40, FieldId::EchoWidth),
];

/// The block-3 property of an effect record key.
///
/// Reverb and Echo are monitor fields; an old document may still carry them
/// as opaque records.  A typed store owns them now.
pub(crate) fn effect_property(key: &[u8; 4]) -> Option<u16> {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    if ((element >> 12) & 0x7) != 3 {
        return None;
    }
    let property = key[0] as u16 | (key[1] as u16) << 8;
    (0x2c..=0x40).contains(&property).then_some(property)
}

/// The model field of one block-3 global monitor property.
pub(crate) fn monitor_field(property: u16) -> Option<FieldId> {
    MONITOR_FIELDS
        .iter()
        .find(|(candidate, _)| *candidate == property)
        .map(|(_, field)| *field)
}

/// One served monitor-assignment property and the path it belongs to.
const MONITOR_PATH_PROPERTIES: &[(u16, MonitorPath, u16)] = &[
    (0x0011, MonitorPath::Main, 0),
    (0x0012, MonitorPath::MainB, 0),
    (0x0013, MonitorPath::Phones, 0),
    (0x0014, MonitorPath::Phones, 1),
    (0x0015, MonitorPath::Phones, 2),
    (0x0016, MonitorPath::Phones, 3),
];

/// Emit the projected block-3 Control Room paths and globals.
fn push_monitor<D: RmeDevice>(records: &mut Vec<Record>, device: &D, state: &MixerState) {
    let order = device.output_display_order();
    for &(property, kind, index) in MONITOR_PATH_PROPERTIES {
        let path = PathId { kind, index };
        let Some(pair) = state
            .monitor
            .paths
            .get(&path)
            .and_then(|channel| channel.fields.get(&FieldId::MonitorAssignment))
            .and_then(|entry| value_number(&entry.value))
        else {
            continue;
        };
        // An unassigned Main Out serves the factory pair (the host law for
        // a stored state without a Main assignment); every other
        // unassigned path serves -1.
        let display = if pair < 0.0 {
            if property == 0x0011 {
                device.factory_main_out_channel()
            } else {
                -1.0
            }
        } else {
            (internal_to_display(&order, pair as usize) * 2) as f32
        };
        records.push((block3_key(property), f32_value(display)));
    }
    // The cue channel is an internal output channel in the model; the client
    // addresses it as a display channel.
    if let Some(channel) = state
        .monitor
        .global
        .fields
        .get(&FieldId::CueChannel)
        .and_then(|entry| value_number(&entry.value))
    {
        let display = if channel < 0.0 {
            -1.0
        } else {
            let channel = channel as usize;
            (internal_to_display(&order, channel / 2) * 2 + channel % 2) as f32
        };
        records.push((block3_key(0x0018), f32_value(display)));
    }
    for &(property, field) in MONITOR_FIELDS {
        let Some(value) = state
            .monitor
            .global
            .fields
            .get(&field)
            .and_then(|entry| value_number(&entry.value))
        else {
            continue;
        };
        records.push((block3_key(property), f32_value(value)));
    }
}

/// One served channel property from the projection.  `None` for a status or
/// static leaf the projection leaves to the seed/status path.
fn state_property(
    state: &MixerState,
    channel: StateChannelId,
    family: Family,
    property: u16,
) -> Option<f32> {
    let field = remote_map::channel_field(family, property)?;
    // Hide state and the layout mask are host-owned dynamic leaves.  They
    // are in the status field list for reset and persistence, but their
    // served value comes from the typed state.
    if matches!(field, FieldId::HideState | FieldId::Reserved1) {
        return state_number(state, channel, field);
    }
    // No Trim is model-owned Host state for the Main-display scan.  Its
    // wire record stays on the seed/status path like the status fields.
    if field == FieldId::NoTrim || crate::mixer_model::STATUS_FIELDS.contains(&field) {
        return None;
    }
    state_number(state, channel, field)
}

#[allow(clippy::too_many_arguments)]
fn push_state_cell(
    records: &mut Vec<Record>,
    state: &MixerState,
    source: StateChannelId,
    source_index: usize,
    source_block: u8,
    dest: usize,
    destination: Destination,
) {
    if dest > u8::MAX as usize || source_index > u8::MAX as usize {
        return;
    }
    let Some(cell) = state
        .cells
        .get(&(Source::Channel(source), destination))
    else {
        return;
    };
    let level = value_number(&cell.level.value).unwrap_or(-300.0);
    let pan = value_number(&cell.pan.value).unwrap_or(0.0);
    let flags = match &cell.flags.value {
        Value::Flags(flags) => flags.bits() as f32,
        other => value_number(other).unwrap_or(0.0),
    };
    let source_index = source_index as u8;
    records.push((
        cell_key(source_index, dest as u8, 0, source_block),
        f32_value(level),
    ));
    records.push((
        cell_key(source_index, dest as u8, 1, source_block),
        f32_value(pan),
    ));
    records.push((
        cell_key(source_index, dest as u8, 2, source_block),
        f32_value(flags),
    ));
}

/// Emit the mixer cells of the projected state.
///
/// The model stores the mono cells.  The wire collapses a linked source pair
/// to its even base channel and a linked output pair to its even destination
/// channel.  The Main destination is the projected display row.
fn push_state_cells<D: RmeDevice>(
    records: &mut Vec<Record>,
    device: &D,
    profile: &DeviceProfile,
    state: &MixerState,
) {
    let order = device.output_display_order();
    let pairs = device.output_pair_count();
    for (family, count) in [
        (Family::Input, device.inputs().len()),
        (Family::Playback, device.playbacks().len()),
    ] {
        for index in 0..count {
            let linked = match family {
                Family::Input => device.input_pair_linked(index / 2),
                Family::Playback => device.playback_linked(index / 2),
                Family::Output => false,
            };
            if linked && index % 2 == 1 {
                continue;
            }
            let Some(source) = family_id(profile, family, index) else {
                continue;
            };
            let source_block = match family {
                Family::Input => BLOCK_SOURCE_INPUT,
                Family::Playback => BLOCK_SOURCE_PLAYBACK,
                Family::Output => continue,
            };
            push_state_cell(
                records,
                state,
                source,
                index,
                source_block,
                MAIN_DESTINATION,
                Destination::Main,
            );
            for display_pair in 0..pairs {
                let internal_pair = display_to_internal_pair(&order, display_pair);
                let output_linked = device.output_linked(internal_pair);
                let sides: &[usize] = if output_linked { &[0] } else { &[0, 1] };
                for &side in sides {
                    let Some(destination) = profile
                        .output_display_order
                        .get(display_pair * 2 + side)
                        .copied()
                    else {
                        continue;
                    };
                    push_state_cell(
                        records,
                        state,
                        source,
                        index,
                        source_block,
                        HARDWARE_DESTINATION_BASE + display_pair * 2 + side,
                        Destination::Output(destination),
                    );
                }
            }
        }
    }
}

pub(crate) fn serialize_state<D: RmeDevice>(
    device: &D,
    profile: &DeviceProfile,
    state: &MixerState,
) -> Vec<u8> {
    let mut records: Vec<Record> = Vec::new();
    let inputs = device.inputs();
    let playbacks = device.playbacks();
    let outputs = device.outputs();
    let order = device.output_display_order();
    // A model without the vendor DSP (the UC) has no EQ or dynamics
    // leaves to serve, whatever fields a reset left in the state store.
    let dsp = device.capabilities().protocol_features;
    let visible = |property: &u16| dsp || !(0x0015..=0x002f).contains(property);

    for pair in 0..(inputs.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_INPUT,
            pair,
            device.input_pair_linked(pair),
            inputs.len(),
        );
    }
    for (index, channel) in inputs.iter().enumerate() {
        let Some(id) = family_id(profile, Family::Input, index) else {
            continue;
        };
        let n = index as u8;
        let linked = device.input_pair_linked(index / 2);
        if !channel_displayed(linked, index) {
            for property in hidden_properties().iter().filter(|property| visible(property)) {
                let value = state_property(state, id, Family::Input, *property)
                    .or_else(|| reset_defaults::read_input(channel, *property));
                if let Some(value) = value {
                    records.push((
                        channel_key(BLOCK_INPUT, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        let label = state_text(state, id, FieldId::Label).unwrap_or_default();
        push_name(&mut records, BLOCK_INPUT, n, &label);
        for property in served_properties(Family::Input).iter().filter(|property| visible(property)) {
            let value = state_property(state, id, Family::Input, *property)
                .or_else(|| reset_defaults::read_input(channel, *property));
            if let Some(value) = value {
                records.push((
                    channel_key(BLOCK_INPUT, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
    }

    for pair in 0..(playbacks.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_PLAYBACK,
            pair,
            device.playback_linked(pair),
            playbacks.len(),
        );
    }
    for (index, channel) in playbacks.iter().enumerate() {
        let Some(id) = family_id(profile, Family::Playback, index) else {
            continue;
        };
        let n = index as u8;
        let linked = device.playback_linked(index / 2);
        if !channel_displayed(linked, index) {
            for property in hidden_properties().iter().filter(|property| visible(property)) {
                let value = state_property(state, id, Family::Playback, *property)
                    .or_else(|| reset_defaults::read_playback(channel, *property));
                if let Some(value) = value {
                    records.push((
                        channel_key(BLOCK_PLAYBACK, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        let label = state_text(state, id, FieldId::Label).unwrap_or_default();
        push_name(&mut records, BLOCK_PLAYBACK, n, &label);
        for property in served_properties(Family::Playback).iter().filter(|property| visible(property)) {
            let value = state_property(state, id, Family::Playback, *property)
                .or_else(|| reset_defaults::read_playback(channel, *property));
            if let Some(value) = value {
                records.push((
                    channel_key(BLOCK_PLAYBACK, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
    }

    for pair in 0..(outputs.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_OUTPUT,
            internal_to_display(&order, pair),
            device.output_linked(pair),
            outputs.len(),
        );
    }
    for (index, channel) in outputs.iter().enumerate() {
        let Some(id) = output_id(device, profile, index) else {
            continue;
        };
        let n = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
        let linked = device.output_linked(index / 2);
        let side = index % 2;
        if !channel_displayed(linked, index) {
            for property in hidden_properties().iter().filter(|property| visible(property)) {
                let value = state_property(state, id, Family::Output, *property)
                    .or_else(|| reset_defaults::read_output(channel, *property, side));
                if let Some(value) = value {
                    records.push((
                        channel_key(BLOCK_OUTPUT, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        let label = state_text(state, id, FieldId::Label).unwrap_or_default();
        push_name(&mut records, BLOCK_OUTPUT, n, &label);
        for property in served_properties(Family::Output).iter().filter(|property| visible(property)) {
            let value = state_property(state, id, Family::Output, *property)
                .or_else(|| reset_defaults::read_output(channel, *property, side));
            if let Some(value) = value {
                records.push((
                    channel_key(BLOCK_OUTPUT, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
        if index % 2 == 0 || !linked {
            let level = state_number(state, id, FieldId::OutputFaderLevel)
                .unwrap_or_else(|| linear_to_db(channel.volume));
            let pan = state_number(state, id, FieldId::OutputFaderBalance)
                .unwrap_or_else(|| pan_to_unit(channel.balance));
            let property = state_number(state, id, FieldId::OutputFaderProperty).unwrap_or(0.0);
            records.push((fader_key(n, 0), f32_value(level)));
            records.push((fader_key(n, 1), f32_value(pan)));
            records.push((fader_key(n, 2), f32_value(property)));
        }
    }

    push_state_cells(&mut records, device, profile, state);
    push_monitor(&mut records, device, state);

    records.sort_by(|a, b| a.0.cmp(&b.0));
    records.dedup_by(|a, b| a.0 == b.0);
    encode_records(&records)
}

/// Serialize the pre-projection model.  This is the differential reference
/// for the serving change; production code uses [`serialize`].
#[cfg(test)]
fn serialize_legacy<D: RmeDevice>(device: &D) -> Vec<u8> {
    let mut records: Vec<Record> = Vec::new();
    let inputs = device.inputs();
    let playbacks = device.playbacks();
    let outputs = device.outputs();
    // The model stores the output block in device order (Phones first on the
    // UC/UCX); the Remote client addresses TotalMix's display row.
    let order = device.output_display_order();

    for pair in 0..(inputs.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_INPUT,
            pair,
            device.input_pair_linked(pair),
            inputs.len(),
        );
    }
    for (index, channel) in inputs.iter().enumerate() {
        let n = index as u8;
        if !channel_displayed(device.input_pair_linked(index / 2), index) {
            for property in hidden_properties() {
                if let Some(value) = reset_defaults::read_input(channel, *property) {
                    records.push((
                        channel_key(BLOCK_INPUT, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        push_name(&mut records, BLOCK_INPUT, n, &channel.name);
        for property in served_properties(Family::Input) {
            if let Some(value) = reset_defaults::read_input(channel, *property) {
                records.push((
                    channel_key(BLOCK_INPUT, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
    }

    for pair in 0..(playbacks.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_PLAYBACK,
            pair,
            device.playback_linked(pair),
            playbacks.len(),
        );
    }
    for (index, channel) in playbacks.iter().enumerate() {
        let n = index as u8;
        if !channel_displayed(device.playback_linked(index / 2), index) {
            for property in hidden_properties() {
                if let Some(value) = reset_defaults::read_playback(channel, *property) {
                    records.push((
                        channel_key(BLOCK_PLAYBACK, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        push_name(&mut records, BLOCK_PLAYBACK, n, &channel.name);
        for property in served_properties(Family::Playback) {
            if let Some(value) = reset_defaults::read_playback(channel, *property) {
                records.push((
                    channel_key(BLOCK_PLAYBACK, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
    }

    for pair in 0..(outputs.len() + 1) / 2 {
        push_link(
            &mut records,
            BLOCK_OUTPUT,
            internal_to_display(&order, pair),
            device.output_linked(pair),
            outputs.len(),
        );
    }
    for (index, channel) in outputs.iter().enumerate() {
        let n = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
        let linked = device.output_linked(index / 2);
        let side = index % 2;
        if !channel_displayed(linked, index) {
            for property in hidden_properties() {
                if let Some(value) = reset_defaults::read_output(channel, *property, side) {
                    records.push((
                        channel_key(BLOCK_OUTPUT, n, *property, 0),
                        f32_value(value),
                    ));
                }
            }
            continue;
        }
        push_name(&mut records, BLOCK_OUTPUT, n, &channel.name);
        for property in served_properties(Family::Output) {
            if let Some(value) = reset_defaults::read_output(channel, *property, side) {
                records.push((
                    channel_key(BLOCK_OUTPUT, n, *property, 0),
                    f32_value(value),
                ));
            }
        }
        // A linked pair has one fader on its left channel; its pan is the
        // pair balance.  A split pair has one fader for each channel and both
        // carry the balance the pair had when it split.
        if index % 2 == 0 || !linked {
            let pan = pan_to_unit(channel.balance);
            records.push((fader_key(n, 0), f32_value(linear_to_db(channel.volume))));
            records.push((fader_key(n, 1), f32_value(pan)));
            // The third fader property is carried at 0 in the captured states.
            records.push((fader_key(n, 2), f32_value(0.0)));
        }
    }

    // Mixer cells: one level, one pan and one flag record for every source
    // and output channel.  A mono channel index addresses one channel; a
    // linked pair is addressed by its even base channel, which stands for
    // both channels (protocol section 4.6).
    let pairs = device.output_pair_count();
    for (index, channel) in inputs.iter().enumerate() {
        push_cells(
            &mut records,
            device,
            ChannelId::Input(index),
            index,
            BLOCK_SOURCE_INPUT,
            device.input_pair_linked(index / 2),
            &channel.pans,
            pairs,
            &order,
        );
    }
    for (index, channel) in playbacks.iter().enumerate() {
        push_cells(
            &mut records,
            device,
            ChannelId::Playback(index),
            index,
            BLOCK_SOURCE_PLAYBACK,
            device.playback_linked(index / 2),
            &channel.pans,
            pairs,
            &order,
        );
    }

    records.sort_by(|a, b| a.0.cmp(&b.0));
    records.dedup_by(|a, b| a.0 == b.0);
    encode_records(&records)
}

/// The key of a block 5 table record.  The record group follows the table
/// index: `group = 1 ^ parity(property)`.
pub fn block5_key(property: u16) -> [u8; 4] {
    let group = 1 ^ (property.count_ones() & 1) as u8;
    let element = 0x5000u16 | ((group as u16) << 15);
    let [prop_lo, prop_hi] = property.to_le_bytes();
    let [elem_lo, elem_hi] = element.to_le_bytes();
    [prop_lo, prop_hi, elem_lo, elem_hi]
}

/// The block-5 properties the host serves as session-derived status rather
/// than persisted mixer state: the undo/redo availability flags, the global
/// refresh and scalar words, the monitor-assignment mode word, and the
/// per-family channel-highlight ranges. Several share a client command key
/// (dual-use, REMOTE-SPEC §4.12.3), so a stored one would replay as a command
/// on a legacy load. The served blob carries them; the persisted blob and the
/// mixer-state round-trip drop them.
pub fn block5_session_status_keys() -> Vec<[u8; 4]> {
    [
        0x0001u16, 0x0003, 0x0006, 0x0007, 0x0008, 0x000a, 0x000b, 0x000c, 0x000d, 0x000e,
        0x000f, 0x0010, 0x0011, 0x0012,
    ]
    .iter()
    .map(|&property| block5_key(property))
    .collect()
}

/// The key of a block 3 table record.  The record group follows the table
/// index: `group = 1 ^ parity(property)`.
pub fn block3_key(property: u16) -> [u8; 4] {
    let group = 1 ^ (property.count_ones() & 1) as u8;
    let element = 0x3000u16 | ((group as u16) << 15);
    let [prop_lo, prop_hi] = property.to_le_bytes();
    let [elem_lo, elem_hi] = element.to_le_bytes();
    [prop_lo, prop_hi, elem_lo, elem_hi]
}

/// The factory defaults of the block 3 table, from the server descriptor
/// template at `0x1401e8f60`.
pub fn default_block3<D: RmeDevice>(device: &D) -> Vec<Record> {
    const DEFAULTS: &[(u16, f32)] = &[
        (0x0000, 0.0),
        (0x0001, 1.0),
        (0x0002, 1.0),
        (0x0003, 0.0),
        (0x0004, 0.0),
        (0x0005, 0.0),
        (0x0006, 0.0),
        (0x0007, 0.0),
        (0x0008, 0.0),
        (0x0009, 0.0),
        (0x000a, 0.0),
        (0x000b, 0.0),
        (0x000c, 0.0),
        (0x000d, 0.0),
        (0x000e, 0.0),
        (0x000f, 1.0),
        (0x0010, 1.0),
        (0x0011, 0.0),
        (0x0012, -1.0),
        (0x0013, -1.0),
        (0x0014, -1.0),
        (0x0015, -1.0),
        (0x0016, -1.0),
        (0x0017, 0.0),
        (0x0018, -1.0),
        (0x0019, 0.0),
        (0x001a, 0.0),
        (0x001b, -20.0),
        // 0x001e is present only on a unit that reports the meter pre/post
        // capability.  The UCX does not; a seeded state that carries it
        // still supplies it through the extra records.
        (0x001f, -10.0),
        (0x0020, 0.0),
        (0x0022, 0.0),
        (0x0023, 0.0),
        (0x0024, 0.0),
        (0x0025, -1.0),
        (0x0026, -3.0),
        (0x0027, 0.0),
        (0x0028, -1.0),
        (0x0029, -1.0),
        (0x002a, -20.0),
        (0x002b, -20.0),
        (0x002c, 0.0),
        (0x002d, 2.0),
        (0x002e, 20.0),
        (0x002f, 20.0),
        (0x0030, 18000.0),
        (0x0031, 100.0),
        (0x0032, 80.0),
        (0x0033, 200.0),
        (0x0034, 1.0),
        (0x0035, 3.0),
        (0x0036, 18000.0),
        (0x0037, 100.0),
        (0x0038, -3.0),
        (0x0039, 0.6),
        (0x003a, 0.0),
        (0x003b, 0.0),
        (0x003c, 0.6),
        (0x003d, 20.0),
        (0x003e, 0.0),
        (0x003f, -3.0),
        (0x0040, 0.6),
        (0x0041, 0.0),
    ];
    DEFAULTS
        .iter()
        .map(|(property, value)| {
            let value = if *property == 0x0011 {
                device.factory_main_out_channel()
            } else {
                *value
            };
            (block3_key(*property), f32_value(value))
        })
        .collect()
}

/// The slot and chunk of one block 5 name-chunk property for this model.
///
/// A slot is `base + 0x100 * chunk + slot`.  The chunk is the property high
/// byte, so the first chunk of a named table shares the base property.
pub fn block5_chunk<D: RmeDevice>(device: &D, key: &[u8; 4]) -> Option<(u16, u16, u16)> {
    let element = key[2] as u16 | (key[3] as u16) << 8;
    if ((element >> 12) & 0x7) != 5 {
        return None;
    }
    let property = key[0] as u16 | (key[1] as u16) << 8;
    let chunk = property >> 8;
    let low = property & 0xff;
    for table in device.block5_tables() {
        let base = table.base;
        let base_low = base & 0xff;
        let base_chunk = base >> 8;
        if low >= base_low
            && low < base_low + table.slots
            && chunk >= base_chunk
            && chunk < base_chunk + 8
        {
            return Some((base, low - base_low, chunk - base_chunk));
        }
    }
    None
}

/// Every block 5 named slot of this model, with its 32-byte default buffer.
///
/// The name is written from byte zero.  The tail after the terminator is
/// opaque server state; a fresh model starts with zeros and a loaded state
/// replaces the whole buffer.
pub fn default_block5_slots<D: RmeDevice>(device: &D) -> Vec<((u16, u16), [u8; 32])> {
    let mut slots = Vec::new();
    for table in device.block5_tables() {
        for slot in 0..table.slots {
            let name = table.label(slot);
            let mut buffer = [0u8; 32];
            let bytes = name.as_bytes();
            let length = bytes.len().min(buffer.len());
            buffer[..length].copy_from_slice(&bytes[..length]);
            slots.push(((table.base, slot), buffer));
        }
    }
    slots
}

/// The display position of an internal output pair.  The order lists the
/// device pair shown at each display position; pairs missing from it keep
/// their device position.
fn internal_to_display(order: &[usize], internal: usize) -> usize {
    order
        .iter()
        .position(|&pair| pair == internal)
        .unwrap_or(internal)
}

/// The sources that carry mixer cells: every input and playback channel,
/// with a linked pair represented by its even base channel.
pub fn cell_sources<D: RmeDevice>(device: &D) -> Vec<(u8, usize)> {
    let mut sources = Vec::new();
    for index in 0..device.inputs().len() {
        if device.input_pair_linked(index / 2) && index % 2 == 1 {
            continue;
        }
        sources.push((BLOCK_SOURCE_INPUT, index));
    }
    for index in 0..device.playbacks().len() {
        if device.playback_linked(index / 2) && index % 2 == 1 {
            continue;
        }
        sources.push((BLOCK_SOURCE_PLAYBACK, index));
    }
    sources
}

/// The source block of a mixer cell: 0 = hardware input, 1 = playback.
pub const BLOCK_SOURCE_INPUT: u8 = 0;
pub const BLOCK_SOURCE_PLAYBACK: u8 = 1;
pub const BLOCK_SOURCE_OUTPUT: u8 = 2;

/// Destination 0 is the Main Out bus.  The hardware output pairs start at
/// destination 2, so pair `p` channel `s` is `2 + 2p + s`.
const MAIN_DESTINATION: usize = 0;
const HARDWARE_DESTINATION_BASE: usize = 2;

/// The internal output pair shown at one display position.
fn display_to_internal_pair(order: &[usize], display: usize) -> usize {
    order.get(display).copied().unwrap_or(display)
}

/// Emit the mixer cells of one source.
///
/// A linked source pair is addressed by its even base channel and stands for
/// both channels; an unlinked pair is addressed per channel.  A linked output
/// pair is addressed by its even base channel; a split pair has one record
/// set for each channel (protocol section 4.6).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn push_cells<D: RmeDevice>(
    records: &mut Vec<Record>,
    device: &D,
    channel: ChannelId,
    source: usize,
    source_block: u8,
    source_linked: bool,
    pans: &[i8],
    pairs: usize,
    order: &[usize],
) {
    if source_linked && source % 2 == 1 {
        return;
    }
    // The Main Out bus is one stereo destination.  A write to it reaches the
    // assigned main output pair, so both destinations carry the same cells.
    if let Some(main) = device.settings().main_out {
        push_cell_set(
            records,
            device,
            channel,
            source,
            source_block,
            MAIN_DESTINATION,
            main,
            0,
            pans,
            source_linked,
            true,
        );
    }
    for display_pair in 0..pairs {
        let internal_pair = display_to_internal_pair(order, display_pair);
        let output_linked = device.output_linked(internal_pair);
        let sides: &[usize] = if output_linked { &[0] } else { &[0, 1] };
        for &side in sides {
            push_cell_set(
                records,
                device,
                channel,
                source,
                source_block,
                HARDWARE_DESTINATION_BASE + display_pair * 2 + side,
                internal_pair,
                side,
                pans,
                source_linked,
                output_linked,
            );
        }
    }
}

/// Emit one cell set (level, pan, flag) for one destination channel.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn push_cell_set<D: RmeDevice>(
    records: &mut Vec<Record>,
    device: &D,
    channel: ChannelId,
    source: usize,
    source_block: u8,
    dest: usize,
    pair: usize,
    side: usize,
    pans: &[i8],
    source_linked: bool,
    paired: bool,
) {
    if dest > u8::MAX as usize || source > u8::MAX as usize {
        return;
    }
    let block = device.matrix_blocks_for_pair(pair)[side];
    // The state carries the displayed source level.  Into a linked
    // destination the client shows the source fader.  Into a split
    // destination it shows the mono block: a linked source pair keeps the
    // fader with the +6.02 dB split display offset, a mono source shows the
    // equal-power panned matrix level.  See the link/rebuild decode in
    // docs/rme/totalmix-fx-2.1/TotalMixFX/totalmix-blocks-decode.c §8.
    let fader = device.volume(channel, pair).ok().map(linear_to_db);
    let level = if paired {
        fader.unwrap_or(-300.0)
    } else if source_linked {
        // A split destination shows the per-block device gain with the
        // +6.02 dB split display offset; a missing cell is the off sentinel.
        device
            .matrix_cell(channel, block)
            .map(|gain| linear_to_db(gain) + 6.02)
            .unwrap_or(SPLIT_OFF_DB)
    } else {
        device
            .matrix_cell(channel, block)
            .map(linear_to_db)
            .unwrap_or(-300.0)
    };
    let pan = if paired {
        pan_to_unit(pans.get(pair).copied().unwrap_or(0))
    } else {
        device
            .pair_block_balance(channel, block)
            .map(|balance| balance as f32 / 100.0)
            .unwrap_or_else(|| {
                if source_linked {
                    if side == 0 {
                        -1.0
                    } else {
                        1.0
                    }
                } else {
                    pan_to_unit(pans.get(pair).copied().unwrap_or(0))
                }
            })
    };
    let solo = device.solo_at(channel, pair).unwrap_or(false);
    let dest = dest as u8;
    let source = source as u8;
    records.push((cell_key(source, dest, 0, source_block), f32_value(level)));
    records.push((cell_key(source, dest, 1, source_block), f32_value(pan)));
    records.push((
        cell_key(source, dest, 2, source_block),
        f32_value(if solo { SOLO_BIT } else { 0.0 }),
    ));
}

/// Status records the host serves for a displayed channel when neither the
/// model serializer nor the seed supplies them.  The seed still wins when it
/// carries the key.
pub fn default_channel_status<D: RmeDevice>(device: &D) -> Vec<Record> {
    // `0x0032` is a static input status record.  A split materialises the
    // odd channel and carries it at its factory value.
    const INPUT_STATUS: [u16; 6] = [0x0006, 0x000c, 0x0012, 0x0013, 0x0030, 0x0032];
    const PLAYBACK_STATUS: [u16; 9] =
        [0x0005, 0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0014, 0x0030];
    let mut records = Vec::new();

    for (index, _) in device.inputs().iter().enumerate() {
        if !channel_displayed(device.input_pair_linked(index / 2), index) {
            continue;
        }
        for property in INPUT_STATUS {
            records.push((
                channel_key(BLOCK_INPUT, index as u8, property, 0),
                f32_value(0.0),
            ));
        }
    }
    for (index, _) in device.playbacks().iter().enumerate() {
        if !channel_displayed(device.playback_linked(index / 2), index) {
            continue;
        }
        for property in PLAYBACK_STATUS {
            records.push((
                channel_key(BLOCK_PLAYBACK, index as u8, property, 0),
                f32_value(0.0),
            ));
        }
    }
    let order = device.output_display_order();
    for (index, _) in device.outputs().iter().enumerate() {
        if !channel_displayed(device.output_linked(index / 2), index) {
            continue;
        }
        let n = (internal_to_display(&order, index / 2) * 2 + index % 2) as u8;
        for property in PLAYBACK_STATUS {
            records.push((
                channel_key(BLOCK_OUTPUT, n, property, 0),
                f32_value(0.0),
            ));
        }
    }
    records
}

#[cfg(test)]
mod tests {
    use totalcontrol_core::channel::{EqBand, EqBandType, InputEq};

    const INPUT_MUTE: u16 = 0x0002;
    const INPUT_GAIN: u16 = 0x0005;
    const INPUT_PHANTOM: u16 = 0x000d;
    const INPUT_PAD: u16 = 0x0014;
    const INPUT_INSTRUMENT: u16 = 0x000e;
    const INPUT_AUTOSET: u16 = 0x0010;
    const INPUT_REFLEVEL: u16 = 0x0004;
    const CHANNEL_PHASE: u16 = 0x0007;
    const CHANNEL_GROUP_MASK: u16 = 0x0033;
    const PLAYBACK_MUTE: u16 = 0x0002;
    const DSP_LOWCUT: u16 = 0x0015;
    const DSP_EQ: u16 = 0x0016;
    const DSP_LOWCUT_SLOPE: u16 = 0x0017;
    const DSP_LOWCUT_FREQ: u16 = 0x0018;
    const DSP_BAND_FREQ: [u16; 3] = [0x0019, 0x001c, 0x001f];
    const DSP_BAND_Q: [u16; 3] = [0x001a, 0x001d, 0x0020];
    const DSP_BAND_GAIN: [u16; 3] = [0x001b, 0x001e, 0x0021];
    const DSP_BAND1_TYPE: u16 = 0x0022;
    const DSP_BAND3_TYPE: u16 = 0x0023;
    const DSP_AUTO_LEVEL: u16 = 0x0024;
    const DSP_DYNAMICS: u16 = 0x0025;
    const DSP_AUTO_MAX_GAIN: u16 = 0x0026;
    const DSP_AUTO_HEADROOM: u16 = 0x0027;
    const DSP_AUTO_RISE: u16 = 0x0028;
    const DSP_GAIN: u16 = 0x0029;
    const DSP_ATTACK: u16 = 0x002a;
    const DSP_RELEASE: u16 = 0x002b;
    const DSP_COMP_THRESHOLD: u16 = 0x002c;
    const DSP_COMP_RATIO: u16 = 0x002d;
    const DSP_EXP_THRESHOLD: u16 = 0x002e;
    const DSP_EXP_RATIO: u16 = 0x002f;

    use super::*;
    use crate::record::decode_records;
    use crate::state_map::{cell_group, group};
    use totalcontrol_core::mock::MockDevice;

    fn records_of(blob: &[u8]) -> std::collections::BTreeMap<[u8; 4], [u8; 4]> {
        decode_records(blob).into_iter().collect()
    }

    /// The channel properties actually emitted, one set per family. Name,
    /// link, cell and fader records are excluded so the result is the served
    /// strip property set.
    fn channel_properties(
        records: &std::collections::BTreeMap<[u8; 4], [u8; 4]>,
    ) -> [std::collections::BTreeSet<u16>; 3] {
        let mut sets: [std::collections::BTreeSet<u16>; 3] = Default::default();
        for key in records.keys() {
            // Cell and fader keys set bit 6 of the last key byte.
            if key[3] & 0x40 != 0 {
                continue;
            }
            let property = key[0] as u16 | (key[1] as u16) << 8;
            if !(0x0002..0x0100).contains(&property) {
                continue;
            }
            let block = (key[3] >> 4) & 0x7;
            if let Some(set) = sets.get_mut(block as usize) {
                set.insert(property);
            }
        }
        sets
    }

    #[test]
    fn factory_names_are_left_to_the_client_table() {
        let mut records = Vec::new();
        push_name(&mut records, BLOCK_OUTPUT, 0, "OUT AN1");
        push_name(&mut records, BLOCK_PLAYBACK, 0, "PCM AN1");
        push_name(&mut records, BLOCK_INPUT, 0, "AN1");
        let text = |blob: &[Record]| {
            let map = records_of(&encode_records(blob));
            let mut out = String::new();
            for key in [
                crate::state_map::channel_key(BLOCK_OUTPUT, 0, 0x0001, 0),
                crate::state_map::channel_key(BLOCK_PLAYBACK, 0, 0x0001, 0),
                crate::state_map::channel_key(BLOCK_INPUT, 0, 0x0001, 0),
            ] {
                let value = map.get(&key).copied().unwrap_or([0; 4]);
                out.push_str(
                    &String::from_utf8_lossy(&value)
                        .trim_end_matches('\0')
                        .to_string(),
                );
                out.push('|');
            }
            out
        };
        assert_eq!(text(&records), "|||");
    }

    #[test]
    fn the_serializer_serves_control_room_globals() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        {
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
        }
        device.set_cue(8, true).expect("cue channel");
        let records = records_of(&serialize(&device));
        let value = |property| {
            crate::record::value_f32(&records[&block3_key(property)])
        };
        // Path assignments serve the display base channel.
        assert_eq!(value(0x0010), 1.0);
        assert_eq!(value(0x0011), 0.0);
        assert_eq!(value(0x0012), 8.0);
        assert_eq!(value(0x0013), 6.0);
        assert_eq!(value(0x0014), 8.0);
        assert_eq!(value(0x0015), -1.0);
        assert_eq!(value(0x0016), -1.0);
        assert_eq!(value(0x0017), 1.0);
        assert_eq!(value(0x0018), 8.0);
        assert_eq!(value(0x0019), 2.0);
        assert_eq!(value(0x0020), 1.0);
        assert_eq!(value(0x0022), 1.0);
        assert_eq!(value(0x001a), 1.0);
        assert_eq!(value(0x001b), -18.0);
        assert_eq!(value(0x001f), -12.0);
        assert_eq!(value(0x0024), 1.0);
        assert_eq!(value(0x0025), 3.0);
        assert_eq!(value(0x0026), -6.0);
        assert_eq!(value(0x0028), 2.0);
        assert_eq!(value(0x0029), 1.0);
        assert_eq!(value(0x002a), -24.0);
        assert_eq!(value(0x002b), -22.0);
    }

    #[test]
    fn an_unassigned_main_serves_the_factory_pair() {
        let device = MockDevice::open_ucx().expect("mock opens");
        assert!(device.settings().main_out.is_none());
        let records = records_of(&serialize(&device));
        let value = |property| {
            crate::record::value_f32(&records[&block3_key(property)])
        };
        // Main Out is always assigned on the wire: with no stored
        // assignment the factory pair serves (UCX display channel 6).
        // Main B has no fallback and serves -1.
        assert_eq!(value(0x0011), 6.0);
        assert_eq!(value(0x0012), -1.0);
    }

    #[test]
    fn a_linked_pair_keeps_its_strip_on_the_base_channel() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.set_input_pair_linked(0, true).expect("link input pair 0");
        let records = records_of(&serialize(&device));
        // The base channel carries the strip and the link record.
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 0, CHANNEL_LINK, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 0, INPUT_MUTE, 0)));
        // The hidden side keeps only the mono device values.
        assert!(!records.contains_key(&channel_key(BLOCK_INPUT, 1, CHANNEL_LINK, 0)));
        assert!(!records.contains_key(&channel_key(BLOCK_INPUT, 1, INPUT_MUTE, 0)));
        assert!(!records.contains_key(&channel_key(BLOCK_INPUT, 1, NAME_PROPERTIES[0], 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, INPUT_GAIN, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, CHANNEL_PHASE, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, CHANNEL_GROUP_MASK, 0)));

        // A split pair has a strip on both channels.
        device
            .set_input_pair_linked(0, false)
            .expect("split input pair 0");
        let records = records_of(&serialize(&device));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, CHANNEL_LINK, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, INPUT_MUTE, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 1, NAME_PROPERTIES[0], 0)));
    }

    #[test]
    fn a_linked_playback_pair_hides_the_odd_strip() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_playback_linked(0, true)
            .expect("link playback pair 0");
        let records = records_of(&serialize(&device));
        assert!(records.contains_key(&channel_key(BLOCK_PLAYBACK, 0, PLAYBACK_MUTE, 0)));
        assert!(!records.contains_key(&channel_key(BLOCK_PLAYBACK, 1, PLAYBACK_MUTE, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_PLAYBACK, 1, INPUT_GAIN, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_PLAYBACK, 1, CHANNEL_GROUP_MASK, 0)));
    }

    #[test]
    fn internal_to_display_follows_the_pair_order() {
        // UCX-style order: display 0 is device pair 1, display 3 is pair 0.
        let order = [1, 2, 3, 0, 4];
        assert_eq!(internal_to_display(&order, 0), 3);
        assert_eq!(internal_to_display(&order, 1), 0);
        assert_eq!(internal_to_display(&order, 2), 1);
        assert_eq!(internal_to_display(&order, 3), 2);
        assert_eq!(internal_to_display(&order, 4), 4);
        assert_eq!(internal_to_display(&order, 9), 9);
    }

    #[test]
    fn a_gain_maps_to_db_and_off_is_the_sentinel() {
        assert_eq!(linear_to_db(1.0), 0.0);
        assert!((linear_to_db(0.5) + 6.02).abs() < 0.01);
        assert_eq!(linear_to_db(0.0), -300.0);
    }

    #[test]
    fn a_pan_maps_to_the_unit_range() {
        assert_eq!(pan_to_unit(0), 0.0);
        assert_eq!(pan_to_unit(-100), -1.0);
        assert_eq!(pan_to_unit(50), 0.5);
    }

    #[test]
    fn the_blob_holds_the_expected_keys() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let blob = serialize(&device);
        let records = records_of(&blob);
        // Input 0 mute, input 8 mute and the output 0 fader.
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 0, INPUT_MUTE, 0)));
        assert!(records.contains_key(&channel_key(BLOCK_INPUT, 8, INPUT_MUTE, 0)));
        assert!(records.contains_key(&fader_key(0, 0)));
        assert!(records.contains_key(&fader_key(0, 1)));
    }

    #[test]
    fn input_switches_are_serialized() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.inputs_mut()[0].phantom = true;
        device.inputs_mut()[0].autoset = true;
        device.inputs_mut()[2].pad = true;
        device.inputs_mut()[2].instrument = true;
        let records = records_of(&serialize(&device));
        assert_eq!(
            records[&channel_key(BLOCK_INPUT, 0, INPUT_PHANTOM, 0)],
            f32_value(1.0)
        );
        assert_eq!(
            records[&channel_key(BLOCK_INPUT, 0, INPUT_AUTOSET, 0)],
            f32_value(1.0)
        );
        assert_eq!(
            records[&channel_key(BLOCK_INPUT, 2, INPUT_PAD, 0)],
            f32_value(1.0)
        );
        assert_eq!(
            records[&channel_key(BLOCK_INPUT, 2, INPUT_INSTRUMENT, 0)],
            f32_value(1.0)
        );
    }

    #[test]
    fn every_displayed_input_carries_its_reference_level_record() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let records = records_of(&serialize(&device));
        for channel in 0..device.inputs().len() {
            let linked = device.input_pair_linked(channel / 2);
            if !channel_displayed(linked, channel) {
                continue;
            }
            assert!(
                records.contains_key(&channel_key(BLOCK_INPUT, channel as u8, INPUT_REFLEVEL, 0)),
                "input {channel} has no reference-level record"
            );
        }
    }

    #[test]
    fn solo_sets_the_cell_bit_only_on_its_submix() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let before = records_of(&serialize(&device));
        assert_eq!(before[&cell_key(0, 2, 2, 0)], f32_value(0.0));

        device
            .set_solo_at(ChannelId::Input(0), 1, true)
            .expect("solo input 0 in pair 1");
        let on = records_of(&serialize(&device));
        // A linked output pair has one record set on its even base channel;
        // the hardware pairs start at destination 2.
        let order = device.output_display_order();
        let soloed = order
            .iter()
            .position(|&pair| pair == 1)
            .expect("internal pair 1 is displayed");
        for display_pair in 0..device.output_pair_count() {
            let expected = if display_pair == soloed { 64.0 } else { 0.0 };
            assert_eq!(
                on[&cell_key(0, (2 + display_pair * 2) as u8, 2, 0)],
                f32_value(expected),
                "display pair {display_pair}"
            );
        }
        // The odd channel of a linked input pair has no record of its own.
        assert!(!on.contains_key(&cell_key(1, 4, 2, 0)));

        device
            .set_solo_at(ChannelId::Input(0), 1, false)
            .expect("unsolo input 0");
        let off = records_of(&serialize(&device));
        assert_eq!(off[&cell_key(0, 2, 2, 0)], f32_value(0.0));
    }

    #[test]
    fn the_main_destination_is_written_when_assigned() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.settings_mut().main_out = Some(1);
        let records = records_of(&serialize(&device));
        assert!(records.contains_key(&cell_key(0, 0, 0, 0)));
        assert!(records.contains_key(&cell_key(0, 2, 0, 0)));
    }

    #[test]
    fn a_playback_source_carries_the_playback_block_bit() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let records = records_of(&serialize(&device));
        // Input 0 and playback 0 are different cells with the same indices.
        assert!(records.contains_key(&cell_key(0, 2, 0, 0)));
        assert!(records.contains_key(&cell_key(0, 2, 0, 1)));
        assert!(records.contains_key(&cell_key(0, 2, 1, 1)));
    }

    #[test]
    fn a_linked_source_pair_uses_its_even_base_channel() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        let records = records_of(&serialize(&device));
        // The unlinked pair has one source per channel.
        assert!(records.contains_key(&cell_key(0, 2, 0, 0)));
        assert!(records.contains_key(&cell_key(1, 2, 0, 0)));
        // Linked input pair 1 is addressed by its even base only.
        assert!(records.contains_key(&cell_key(2, 2, 0, 0)));
        assert!(!records.contains_key(&cell_key(3, 2, 0, 0)));
    }

    #[test]
    fn a_split_output_pair_serializes_both_channels() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let pair = device.output_display_order()[1];
        device
            .set_output_linked(pair, false)
            .expect("split the display pair 1");
        let records = records_of(&serialize(&device));
        // Hardware pair 1 is destination 4 (left) and 5 (right).
        assert!(records.contains_key(&cell_key(0, 4, 0, 0)));
        assert!(records.contains_key(&cell_key(0, 5, 0, 0)));
        // A linked input pair still has no record on its odd channel.
        assert!(!records.contains_key(&cell_key(1, 4, 0, 0)));
    }

    #[test]
    fn a_playback_cell_carries_its_level() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let pair = device.output_display_order()[0];
        device
            .set_volume(ChannelId::Playback(0), pair, 0.5)
            .expect("route playback 0");
        let records = records_of(&serialize(&device));
        let level = crate::record::value_f32(&records[&cell_key(0, 2, 0, 1)]);
        assert!((level - linear_to_db(0.5)).abs() < 0.001);
    }

    #[test]
    fn a_linked_output_pair_writes_one_fader_and_a_split_pair_two() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let linked = records_of(&serialize(&device));
        assert!(linked.contains_key(&fader_key(0, 0)));
        assert!(linked.contains_key(&fader_key(0, 1)));
        assert_eq!(linked[&fader_key(0, 2)], f32_value(0.0));
        assert!(!linked.contains_key(&fader_key(1, 0)));

        let pair = device.output_display_order()[0];
        device.set_output_linked(pair, false).expect("split");
        let split = records_of(&serialize(&device));
        assert!(split.contains_key(&fader_key(0, 0)));
        assert!(split.contains_key(&fader_key(1, 0)));
        assert_eq!(split[&fader_key(0, 1)], f32_value(0.0));
        assert_eq!(split[&fader_key(1, 1)], f32_value(0.0));
    }

    #[test]
    fn a_pair_writes_its_link_record_on_the_displayed_channels() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.set_input_pair_linked(0, true).expect("link");
        let linked = records_of(&serialize(&device));
        assert_eq!(
            linked[&channel_key(BLOCK_INPUT, 0, CHANNEL_LINK, 0)],
            f32_value(1.0)
        );
        assert!(
            !linked.contains_key(&channel_key(BLOCK_INPUT, 1, CHANNEL_LINK, 0)),
            "the hidden side of a linked pair carries no link record"
        );
        device.set_input_pair_linked(0, false).expect("split");
        let split = records_of(&serialize(&device));
        assert_eq!(
            split[&channel_key(BLOCK_INPUT, 0, CHANNEL_LINK, 0)],
            f32_value(0.0)
        );
        assert_eq!(
            split[&channel_key(BLOCK_INPUT, 1, CHANNEL_LINK, 0)],
            f32_value(0.0)
        );
    }

    #[test]
    fn the_eq_and_dynamics_values_reach_their_captured_properties() {
        use totalcontrol_core::channel::EqBand;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        device.inputs_mut()[0].eq = Some(InputEq {
            enabled: true,
            bands: [
                EqBand {
                    band_type: EqBandType::LowShelf,
                    freq_hz: 100,
                    q: 0.5,
                    gain_db: -3.0,
                },
                EqBand {
                    band_type: EqBandType::Bell,
                    freq_hz: 1000,
                    q: 1.0,
                    gain_db: -6.0,
                },
                EqBand {
                    band_type: EqBandType::LowPass,
                    freq_hz: 10_000,
                    q: 2.0,
                    gain_db: -9.0,
                },
            ],
            low_cut_freq_hz: 500,
            low_cut_slope_db_oct: 24,
            low_cut_enabled: true,
        });
        device.inputs_mut()[0].dynamics = Some(Dynamics {
            on: true,
            gain_db: 5.0,
            attack_ms: 50,
            release_ms: 500,
            comp_threshold_db: -40.0,
            comp_ratio: 4.0,
            exp_threshold_db: -70.0,
            exp_ratio: 3.0,
            auto_level: true,
            auto_max_gain_db: 12.0,
            auto_headroom_db: 9.0,
            auto_rise_s: 7.5,
        });
        let records = records_of(&serialize(&device));
        let input = |property| channel_key(BLOCK_INPUT, 0, property, 0);
        assert_eq!(records[&input(DSP_LOWCUT)], f32_value(1.0));
        assert_eq!(records[&input(DSP_EQ)], f32_value(1.0));
        assert_eq!(records[&input(DSP_LOWCUT_SLOPE)], f32_value(3.0));
        assert_eq!(records[&input(DSP_LOWCUT_FREQ)], f32_value(500.0));
        // Band 1 properties carry the low band, band 2 the mid, band 3 the high.
        assert_eq!(records[&input(DSP_BAND_FREQ[0])], f32_value(100.0));
        assert_eq!(records[&input(DSP_BAND_Q[0])], f32_value(0.5));
        assert_eq!(records[&input(DSP_BAND_GAIN[0])], f32_value(-3.0));
        assert_eq!(records[&input(DSP_BAND_FREQ[1])], f32_value(1000.0));
        assert_eq!(records[&input(DSP_BAND_GAIN[1])], f32_value(-6.0));
        assert_eq!(records[&input(DSP_BAND_FREQ[2])], f32_value(10_000.0));
        assert_eq!(records[&input(DSP_BAND_GAIN[2])], f32_value(-9.0));
        assert_eq!(records[&input(DSP_BAND1_TYPE)], f32_value(1.0));
        assert_eq!(records[&input(DSP_BAND3_TYPE)], f32_value(2.0));
        assert_eq!(records[&input(DSP_AUTO_LEVEL)], f32_value(1.0));
        assert_eq!(records[&input(DSP_DYNAMICS)], f32_value(1.0));
        assert_eq!(records[&input(DSP_AUTO_MAX_GAIN)], f32_value(12.0));
        assert_eq!(records[&input(DSP_AUTO_HEADROOM)], f32_value(9.0));
        assert_eq!(records[&input(DSP_AUTO_RISE)], f32_value(7.5));
        assert_eq!(records[&input(DSP_GAIN)], f32_value(5.0));
        assert_eq!(records[&input(DSP_ATTACK)], f32_value(50.0));
        assert_eq!(records[&input(DSP_RELEASE)], f32_value(500.0));
        assert_eq!(records[&input(DSP_COMP_THRESHOLD)], f32_value(-40.0));
        assert_eq!(records[&input(DSP_COMP_RATIO)], f32_value(4.0));
        assert_eq!(records[&input(DSP_EXP_THRESHOLD)], f32_value(-70.0));
        assert_eq!(records[&input(DSP_EXP_RATIO)], f32_value(3.0));
    }

    #[test]
    fn every_emitted_key_follows_its_group_rule() {
        let device = MockDevice::open_ucx().expect("mock opens");
        let blob = serialize(&device);
        for (key, _) in decode_records(&blob) {
            let property = key[0] as u16 | (key[1] as u16) << 8;
            let element = key[2] as u16 | (key[3] as u16) << 8;
            let block = ((element >> 12) & 0x7) as u8;
            let observed = (element >> 15) as u8;
            if (key[3] & 0x7f) == 0x42 {
                assert_eq!(observed, group(4, element as u8, property), "{key:02x?}");
            } else if (key[3] & 0x40) == 0x40 {
                let field = property as u8;
                let dest = (property >> 8) as u8;
                assert_eq!(
                    observed,
                    cell_group(element as u8, dest, key[3] & 1, field),
                    "{key:02x?}"
                );
            } else if (0..=2).contains(&block) {
                let channel = ((element >> 4) & 0xff) as u8;
                assert_eq!(observed, group(block, channel, property), "{key:02x?}");
            }
        }
    }

    #[test]
    fn a_mute_change_appears_in_the_blob() {
        use totalcontrol_core::RmeDevice as _;
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let before = records_of(&serialize(&device));
        let key = channel_key(BLOCK_INPUT, 0, INPUT_MUTE, 0);
        assert_eq!(before[&key], f32_value(0.0));
        device.inputs_mut()[0].mute = true;
        let after = records_of(&serialize(&device));
        assert_eq!(after[&key], f32_value(1.0));
    }

    fn is_main_cell(key: &[u8; 4]) -> bool {
        crate::state_map::cell_source_block(key).is_some() && key[1] == 0
    }

    /// The Control Room block-3 records the projection now serves.  The
    /// legacy serializer predates the monitor projection.
    fn is_projected_monitor(key: &[u8; 4]) -> bool {
        let element = key[2] as u16 | (key[3] as u16) << 8;
        let block = (element >> 12) & 0x7;
        let property = key[0] as u16 | (key[1] as u16) << 8;
        block == 3
            && (property == 0x0018
                || MONITOR_FIELDS.iter().any(|(p, _)| *p == property)
                || MONITOR_PATH_PROPERTIES
                    .iter()
                    .any(|(p, _, _)| *p == property))
    }

    #[test]
    fn the_projection_serializer_matches_the_legacy_blob_apart_from_main() {
        use totalcontrol_core::RmeDevice as _;

        let mut devices = Vec::new();

        devices.push(MockDevice::open_ucx().expect("mock opens"));
        devices.push(MockDevice::open_uc().expect("mock opens"));

        let mut split = MockDevice::open_ucx().expect("mock opens");
        split.set_input_pair_linked(0, false).expect("split input");
        split.set_output_linked(0, false).expect("split output");
        split.inputs_mut()[0].volumes[0] = 0.5;
        split.inputs_mut()[0].pans[0] = 25;
        split.inputs_mut()[2].volumes[4] = 0.25;
        split.inputs_mut()[2].pans[4] = -40;
        devices.push(split);

        let mut linked = MockDevice::open_ucx().expect("mock opens");
        linked.inputs_mut()[0].volumes[0] = 0.5;
        linked.inputs_mut()[0].pans[0] = 25;
        linked.outputs_mut()[0].no_trim = true;
        linked.settings_mut().main_out = Some(1);
        linked
            .set_solo_at(ChannelId::Input(0), 1, true)
            .expect("solo input");
        devices.push(linked);

        let mut uc_split = MockDevice::open_uc().expect("mock opens");
        uc_split
            .set_input_pair_linked(0, false)
            .expect("split UC input");
        uc_split
            .set_output_linked(1, false)
            .expect("split UC output");
        uc_split.inputs_mut()[0].volumes[0] = 0.5;
        uc_split.inputs_mut()[0].pans[0] = 25;
        uc_split.playbacks_mut()[0].volumes[2] = 0.25;
        uc_split.playbacks_mut()[0].pans[2] = -25;
        devices.push(uc_split);

        let mut effects = MockDevice::open_ucx().expect("mock opens");
        effects.inputs_mut()[0].eq = Some(InputEq {
            enabled: true,
            bands: [
                EqBand {
                    band_type: EqBandType::Bell,
                    freq_hz: 100,
                    q: 0.5,
                    gain_db: -3.0,
                },
                EqBand {
                    band_type: EqBandType::Bell,
                    freq_hz: 1000,
                    q: 1.0,
                    gain_db: -6.0,
                },
                EqBand {
                    band_type: EqBandType::LowPass,
                    freq_hz: 10_000,
                    q: 2.0,
                    gain_db: -9.0,
                },
            ],
            low_cut_freq_hz: 500,
            low_cut_slope_db_oct: 24,
            low_cut_enabled: true,
        });
        effects.inputs_mut()[0].dynamics = Some(Dynamics {
            on: true,
            gain_db: 5.0,
            attack_ms: 50,
            release_ms: 500,
            comp_threshold_db: -40.0,
            comp_ratio: 4.0,
            exp_threshold_db: -70.0,
            exp_ratio: 3.0,
            auto_level: true,
            auto_max_gain_db: 12.0,
            auto_headroom_db: 9.0,
            auto_rise_s: 7.5,
        });
        devices.push(effects);

        for device in devices {
            let legacy = records_of(&serialize_legacy(&device));
            let projected = records_of(&serialize(&device));
            let mut main_rows = 0;
            for key in legacy.keys().chain(projected.keys()) {
                if is_main_cell(key) {
                    main_rows += 1;
                    continue;
                }
                if is_projected_monitor(key) {
                    continue;
                }
                assert_eq!(
                    legacy.get(key),
                    projected.get(key),
                    "{} differs outside the Main display at {key:02x?}",
                    device.model_name()
                );
            }
            assert!(
                main_rows > 0,
                "{} has no Main display records",
                device.model_name()
            );
        }
    }

    #[test]
    fn a_uc_state_with_eq_fields_serves_no_eq_or_dynamics_records() {
        // A reset on the UC writes EQ/dynamics defaults into the state
        // store. The served state must still carry none of properties
        // 0x0015..=0x002f, matching what TotalMix FX serves for a UC.
        use totalcontrol_core::RmeDevice as _;
        let device = MockDevice::open_uc().expect("mock opens");
        let profile = &crate::mixer_profile::for_device(&device);
        let mut state = crate::mixer_projection::project(&device, profile);
        let id = crate::mixer_projection::family_id(profile, Family::Input, 0)
            .expect("input 0 id");
        let channel = state.channels.get_mut(&id).expect("input 0 state");
        for field in [FieldId::EqBand1Gain, FieldId::DynamicsEnabled] {
            channel.fields.insert(
                field,
                crate::mixer_model::FieldValue {
                    value: Value::Number(3.0),
                    meta: crate::mixer_model::ValueMeta::default(),
                },
            );
        }
        let observed = channel_properties(&records_of(&serialize_state(
            &device, profile, &state,
        )));
        for (block, set) in observed.iter().enumerate() {
            assert!(
                !set.iter().any(|property| (0x0015..=0x002f).contains(property)),
                "block {block} serves EQ/dynamics properties on the UC: {set:?}"
            );
        }
        // The UCX still serves the full strip.
        let ucx = MockDevice::open_ucx().expect("mock opens");
        let ucx_observed = channel_properties(&records_of(&serialize(&ucx)));
        assert!(
            ucx_observed[0].contains(&0x0025),
            "UCX input strip keeps dynamics properties: {:?}",
            ucx_observed[0]
        );
    }

    #[test]
    fn the_serialized_strip_property_sets_are_unchanged() {
        use crate::reset_defaults::{INPUT_FIELDS, OUTPUT_FIELDS, PLAYBACK_FIELDS};
        use std::collections::BTreeSet;
        use totalcontrol_core::RmeDevice as _;

        for device in [
            MockDevice::open_ucx().expect("mock opens"),
            MockDevice::open_uc().expect("mock opens"),
        ] {
            let dsp = device.capabilities().protocol_features;
            let observed = channel_properties(&records_of(&serialize(&device)));
            for (family, block, legacy) in [
                (Family::Input, BLOCK_INPUT, INPUT_FIELDS),
                (Family::Playback, BLOCK_PLAYBACK, PLAYBACK_FIELDS),
                (Family::Output, BLOCK_OUTPUT, OUTPUT_FIELDS),
            ] {
                let mut expected: BTreeSet<u16> = legacy.iter().copied().collect();
                if !dsp {
                    // A model without the DSP has no EQ or dynamics leaves,
                    // so the strip reader emits no record for them.
                    expected.retain(|property| !(0x0015..=0x002f).contains(property));
                }
                assert_eq!(
                    observed[block as usize],
                    expected,
                    "{} / {family:?}",
                    device.model_name()
                );
                let served: BTreeSet<u16> = served_properties(family).iter().copied().collect();
                assert!(
                    observed[block as usize].is_subset(&served),
                    "{} / {family:?} is not covered by the served list",
                    device.model_name()
                );
            }
        }
    }
}
