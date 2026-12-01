//! The state blob, serialized from a device model.
//!
//! Every record is built from a model field through the key rule in
//! [`crate::state_map`], so the server and the client agree on the key
//! without a table.
//!
//! The mapping covers the channel fields, the channel names, the EQ and
//! dynamics values, the output faders and the mixer cells.  Parameters that
//! the model does not carry, or whose state scale is not established, are
//! listed in [`NOT_SERIALIZED`] and are absent from the blob; the client
//! shows their default.

use totalcontrol_core::channel::{EqBandType, InputEq};
use totalcontrol_core::{ChannelId, Dynamics, RmeDevice};

use crate::record::{encode_records, f32_value, Record};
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
const CHANNEL_FXRETURN: u16 = 0x0003;
const CHANNEL_PHASE: u16 = 0x0007;
const CHANNEL_WIDTH: u16 = 0x0009;
const CHANNEL_PFL: u16 = 0x000a;
const CHANNEL_RECORD: u16 = 0x000f;
const CHANNEL_TALKBACK: u16 = 0x0011;
const OUTPUT_REFLEVEL: u16 = 0x0004;
const OUTPUT_MS: u16 = 0x0008;
const OUTPUT_FXSEND: u16 = 0x000b;

/// Input channel properties.
const INPUT_REFLEVEL: u16 = 0x0004;
const INPUT_GAIN: u16 = 0x0005;
const INPUT_PHANTOM: u16 = 0x000d;
const INPUT_PAD: u16 = 0x0014;
const INPUT_INSTRUMENT: u16 = 0x000e;
const INPUT_MUTE: u16 = 0x0002;
const INPUT_MS: u16 = 0x0008;
const INPUT_FXSEND: u16 = 0x000b;
/// AutoSet automatic gain reduction. Inputs carry the control; playback and
/// output are status and serialized as zero.
const INPUT_AUTOSET: u16 = 0x0010;

/// Output channel properties.
const OUTPUT_MUTE: u16 = 0x0002;
const OUTPUT_FXRETURN: u16 = 0x0003;
const OUTPUT_PHASE: u16 = 0x0007;
const OUTPUT_TALKBACK: u16 = 0x0011;

/// Playback channel properties.
const PLAYBACK_MUTE: u16 = 0x0002;
const PLAYBACK_MS: u16 = 0x0008;
const PLAYBACK_FXSEND: u16 = 0x000b;

/// DSP properties, shared by the input and output channel blocks.
const DSP_LOWCUT: u16 = 0x0015;
const DSP_EQ: u16 = 0x0016;
const DSP_LOWCUT_SLOPE: u16 = 0x0017;
const DSP_LOWCUT_FREQ: u16 = 0x0018;
/// Band 1 frequency, Q and gain, then band 2 and band 3.
const DSP_BAND_FREQ: [u16; 3] = [0x0019, 0x001c, 0x001f];
const DSP_BAND_Q: [u16; 3] = [0x001a, 0x001d, 0x0020];
const DSP_BAND_GAIN: [u16; 3] = [0x001b, 0x001e, 0x0021];
/// Band 1 and band 3 type; band 2 is fixed to Bell.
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

/// Name properties: four records of four ASCII bytes.
const NAME_PROPERTIES: [u16; 4] = [0x0001, 0x0101, 0x0201, 0x0301];

/// Solo flag in mixer-cell property 2.  The client writes 64 to solo a
/// source and 0 to clear it.
const SOLO_BIT: f32 = 64.0;

/// Off level of a cell inside a split output pair.  The host writes this
/// near-off value when it creates the split pair's cells.
pub const SPLIT_OFF_DB: f32 = -293.98;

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

/// The group-mask record: the mute and solo group membership bitmask.
const CHANNEL_GROUP_MASK: u16 = 0x0033;

/// Whether the state carries the channel strip of one channel.
///
/// A linked pair is one strip on its even base channel; a split pair has one
/// strip per channel.  The hidden side of a linked pair keeps only its mono
/// device values (gain, phase, group mask), as the host serializer's device
/// path does (`totalmix-blocks-decode.c` section 8.6).
fn channel_displayed(linked: bool, channel: usize) -> bool {
    channel % 2 == 0 || !linked
}

/// The records a hidden channel carries: the mono device values that are not
/// part of the channel strip.
fn push_mono_channel(
    records: &mut Vec<Record>,
    block: u8,
    channel: u8,
    gain: f32,
    phase: bool,
) {
    records.push((channel_key(block, channel, INPUT_GAIN, 0), f32_value(gain)));
    records.push((
        channel_key(block, channel, CHANNEL_PHASE, 0),
        switch(phase),
    ));
    // The model has no mute or solo groups, so the mask is zero.  The host
    // emits the record for every channel, hidden or displayed.
    records.push((
        channel_key(block, channel, CHANNEL_GROUP_MASK, 0),
        f32_value(0.0),
    ));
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

/// The state code of one EQ band type.
///
/// Band 1 exposes Bell and Low Shelf.  Band 2 is fixed to Bell.  Band 3
/// exposes Bell, High Shelf and Low Pass.  The core model uses `Off` as the
/// host-side bypass, which the device stores as Bell at 0 dB.
fn band_type_code(band: usize, kind: EqBandType) -> f32 {
    match (band, kind) {
        (0, EqBandType::LowShelf) => 1.0,
        (2, EqBandType::HighShelf) => 1.0,
        (2, EqBandType::LowPass) => 2.0,
        _ => 0.0,
    }
}

/// The state code of the low-cut slope: 0..3 = 6/12/18/24 dB per octave.
fn low_cut_slope_code(db_oct: u8) -> f32 {
    (db_oct / 6).saturating_sub(1).min(3) as f32
}

/// The low-cut filter and the three EQ bands of one channel strip.
fn push_eq(records: &mut Vec<Record>, block: u8, channel: u8, eq: &InputEq) {
    let key = |property| channel_key(block, channel, property, 0);
    records.push((key(DSP_LOWCUT), switch(eq.low_cut_enabled)));
    records.push((key(DSP_EQ), switch(eq.enabled)));
    records.push((
        key(DSP_LOWCUT_SLOPE),
        f32_value(low_cut_slope_code(eq.low_cut_slope_db_oct)),
    ));
    records.push((key(DSP_LOWCUT_FREQ), f32_value(eq.low_cut_freq_hz as f32)));
    for (band, settings) in eq.bands.iter().enumerate() {
        records.push((key(DSP_BAND_FREQ[band]), f32_value(settings.freq_hz as f32)));
        records.push((key(DSP_BAND_Q[band]), f32_value(settings.q)));
        records.push((key(DSP_BAND_GAIN[band]), f32_value(settings.gain_db)));
    }
    records.push((
        key(DSP_BAND1_TYPE),
        f32_value(band_type_code(0, eq.bands[0].band_type)),
    ));
    records.push((
        key(DSP_BAND3_TYPE),
        f32_value(band_type_code(2, eq.bands[2].band_type)),
    ));
}

/// The compressor, expander and Auto Level values of one channel strip.
fn push_dynamics(records: &mut Vec<Record>, block: u8, channel: u8, dynamics: &Dynamics) {
    let key = |property| channel_key(block, channel, property, 0);
    records.push((key(DSP_AUTO_LEVEL), switch(dynamics.auto_level)));
    records.push((key(DSP_DYNAMICS), switch(dynamics.on)));
    records.push((key(DSP_AUTO_MAX_GAIN), f32_value(dynamics.auto_max_gain_db)));
    records.push((key(DSP_AUTO_HEADROOM), f32_value(dynamics.auto_headroom_db)));
    records.push((key(DSP_AUTO_RISE), f32_value(dynamics.auto_rise_s)));
    records.push((key(DSP_GAIN), f32_value(dynamics.gain_db)));
    // The device stores attack and release as milliseconds plus one.
    records.push((
        key(DSP_ATTACK),
        f32_value(dynamics.attack_ms.saturating_add(1) as f32),
    ));
    records.push((
        key(DSP_RELEASE),
        f32_value(dynamics.release_ms.saturating_add(1) as f32),
    ));
    records.push((
        key(DSP_COMP_THRESHOLD),
        f32_value(dynamics.comp_threshold_db),
    ));
    records.push((key(DSP_COMP_RATIO), f32_value(dynamics.comp_ratio)));
    records.push((key(DSP_EXP_THRESHOLD), f32_value(dynamics.exp_threshold_db)));
    records.push((key(DSP_EXP_RATIO), f32_value(dynamics.exp_ratio)));
}

/// Serialize the model of `device` into one state blob.
pub fn serialize<D: RmeDevice>(device: &D) -> Vec<u8> {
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
            push_mono_channel(
                &mut records,
                BLOCK_INPUT,
                n,
                channel.gain.unwrap_or(0) as f32,
                channel.phase,
            );
            continue;
        }
        push_name(&mut records, BLOCK_INPUT, n, &channel.name);
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_FXRETURN, 0),
            f32_value(-65.0),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_PHASE, 0),
            switch(channel.phase),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_MS, 0),
            switch(channel.ms_proc),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_WIDTH, 0),
            f32_value(channel.width),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_PFL, 0),
            switch(channel.pfl),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_RECORD, 0),
            switch(channel.record),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_TALKBACK, 0),
            f32_value(-1.0),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_FXSEND, 0),
            f32_value(channel.fx_send_db),
        ));
        let ref_level = channel
            .level
            .map(|level| level.code() as f32)
            .unwrap_or(channel.ref_level as f32);
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_REFLEVEL, 0),
            f32_value(ref_level),
        ));
        // The state carries the raw preamp step (0..65), not dB.
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_GAIN, 0),
            f32_value(channel.gain.unwrap_or(0) as f32),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, CHANNEL_GROUP_MASK, 0),
            f32_value(0.0),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_PHANTOM, 0),
            switch(channel.phantom),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_PAD, 0),
            switch(channel.pad),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_INSTRUMENT, 0),
            switch(channel.instrument),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_AUTOSET, 0),
            switch(channel.autoset),
        ));
        if let Some(eq) = &channel.eq {
            push_eq(&mut records, BLOCK_INPUT, n, eq);
        }
        if let Some(dynamics) = &channel.dynamics {
            push_dynamics(&mut records, BLOCK_INPUT, n, dynamics);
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
            push_mono_channel(&mut records, BLOCK_PLAYBACK, n, 0.0, channel.phase);
            continue;
        }
        push_name(&mut records, BLOCK_PLAYBACK, n, &channel.name);
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, INPUT_AUTOSET, 0),
            f32_value(0.0),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_FXRETURN, 0),
            f32_value(-65.0),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, OUTPUT_REFLEVEL, 0),
            f32_value(1.0),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, INPUT_GAIN, 0),
            f32_value(0.0),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_GROUP_MASK, 0),
            f32_value(0.0),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_PHASE, 0),
            switch(channel.phase),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_MS, 0),
            switch(channel.ms_proc),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_WIDTH, 0),
            f32_value(channel.width),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_PFL, 0),
            switch(channel.pfl),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_RECORD, 0),
            switch(channel.record),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, CHANNEL_TALKBACK, 0),
            f32_value(channel.talkback_select as f32),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_FXSEND, 0),
            f32_value(channel.fx_send_db),
        ));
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
        if !channel_displayed(linked, index) {
            push_mono_channel(&mut records, BLOCK_OUTPUT, n, 0.0, channel.phase_l);
            continue;
        }
        push_name(&mut records, BLOCK_OUTPUT, n, &channel.name);
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, INPUT_AUTOSET, 0),
            f32_value(0.0),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_FXRETURN, 0),
            f32_value(channel.fx_return_db),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_FXSEND, 0),
            f32_value(-300.0),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_REFLEVEL, 0),
            f32_value(channel.ref_level as f32),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_MS, 0),
            switch(channel.ms_proc),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, CHANNEL_WIDTH, 0),
            f32_value(channel.width),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, CHANNEL_PFL, 0),
            switch(channel.pfl),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, CHANNEL_RECORD, 0),
            switch(channel.record),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_TALKBACK, 0),
            switch(channel.talkback),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_PHASE, 0),
            switch(channel.phase_l),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, CHANNEL_GROUP_MASK, 0),
            f32_value(0.0),
        ));
        if let Some(eq) = &channel.eq {
            push_eq(&mut records, BLOCK_OUTPUT, n, eq);
        }
        if let Some(dynamics) = &channel.dynamics {
            push_dynamics(&mut records, BLOCK_OUTPUT, n, dynamics);
        }
        // A linked pair has one fader on its left channel.  A split pair
        // has one fader for each channel; its output strip has no balance.
        if index % 2 == 0 || !linked {
            let pan = if linked {
                pan_to_unit(channel.balance)
            } else {
                0.0
            };
            records.push((fader_key(n, 0), f32_value(linear_to_db(channel.volume))));
            records.push((fader_key(n, 1), f32_value(pan)));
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
pub fn default_block3() -> Vec<Record> {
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
        (0x001e, 0.0),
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
        .map(|(property, value)| (block3_key(*property), f32_value(*value)))
        .collect()
}

/// The default factory names of the block 5 name tables.
///
/// The client's menus use complete slot lists.  A slot is four-byte chunks
/// at `base + 0x100 * chunk + slot`; a chunk after the name is zero.
pub fn default_block5_names() -> Vec<Record> {
    const TABLES: &[(&str, u16, usize)] = &[
        ("Mix", 0x0014, 8),
        ("EQ Preset", 0x0080, 16),
        ("Dynamics Preset", 0x0090, 16),
        ("Reverb Preset", 0x00a0, 16),
        ("Echo Preset", 0x00b0, 16),
        ("<Empty>", 0x00c0, 30),
        ("Room EQ Preset", 0x00e0, 16),
        ("Layout", 0x2014, 6),
    ];
    let mut records = Vec::new();
    for (prefix, base, slots) in TABLES {
        for slot in 0..*slots {
            let name = if *prefix == "<Empty>" {
                (*prefix).to_string()
            } else {
                format!("{prefix} {}", slot + 1)
            };
            push_block5_name(&mut records, *base, slot as u16, &name);
        }
    }
    records
}

fn push_block5_name(records: &mut Vec<Record>, base: u16, slot: u16, name: &str) {
    let bytes = name.as_bytes();
    let mut chunks = bytes.len().div_ceil(4);
    if bytes.len() % 4 == 0 {
        chunks += 1;
    }
    for chunk in 0..chunks {
        let mut value = [0u8; 4];
        for (i, byte) in bytes
            .iter()
            .skip(chunk * 4)
            .take(4)
            .enumerate()
        {
            value[i] = *byte;
        }
        let property = base + 0x100 * chunk as u16 + slot;
        records.push((block5_key(property), value));
    }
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
    use super::*;
    use crate::record::decode_records;
    use crate::state_map::{cell_group, group};
    use totalcontrol_core::mock::MockDevice;

    fn records_of(blob: &[u8]) -> std::collections::BTreeMap<[u8; 4], [u8; 4]> {
        decode_records(blob).into_iter().collect()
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
        device
            .set_output_linked(1, false)
            .expect("split output pair 1");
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
        device
            .set_volume(ChannelId::Playback(0), 0, 0.5)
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
        assert!(!linked.contains_key(&fader_key(1, 0)));

        device.set_output_linked(0, false).expect("split");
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
        assert_eq!(records[&input(DSP_ATTACK)], f32_value(51.0));
        assert_eq!(records[&input(DSP_RELEASE)], f32_value(501.0));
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
}
