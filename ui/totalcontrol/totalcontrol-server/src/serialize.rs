//! The state blob, serialized from a device model.
//!
//! Every record is built from a model field through the key rule in
//! [`crate::state_map`], so the server and the client agree on the key
//! without a table.
//!
//! The mapping covers the channel fields, the channel names, the output
//! faders and the mixer cells.  Parameters that the model does not carry yet
//! are listed in [`NOT_SERIALIZED`] and are absent from the blob; the client
//! shows their default.

use totalcontrol_core::RmeDevice;

use crate::record::{encode_records, f32_value, Record};
use crate::state_map::{
    cell_key, channel_key, fader_key, BLOCK_INPUT, BLOCK_OUTPUT, BLOCK_PLAYBACK,
};

/// Parameters the model does not carry yet.
pub const NOT_SERIALIZED: &[&str] = &[
    "input gain in dB (raw device value)",
    "input reference level",
    "EQ bands and dynamics values",
    "stereo link",
    "record enable",
    "solo",
    "width",
    "Control Room block",
    "block 3 settings",
    "block 5 layout strings",
];

/// Input channel properties.
const INPUT_MUTE: u16 = 0x0002;
const INPUT_PHASE: u16 = 0x0007;
const INPUT_MS: u16 = 0x0008;
const INPUT_FXSEND: u16 = 0x000b;
const INPUT_LOWCUT: u16 = 0x0015;
const INPUT_EQ1_GAIN: u16 = 0x001b;
const INPUT_DYNAMICS: u16 = 0x0025;

/// Output channel properties.
const OUTPUT_MUTE: u16 = 0x0002;
const OUTPUT_FXRETURN: u16 = 0x0003;
const OUTPUT_PHASE: u16 = 0x0007;
const OUTPUT_TALKBACK: u16 = 0x0011;
const OUTPUT_LOWCUT: u16 = 0x0015;
const OUTPUT_DYNAMICS: u16 = 0x0025;

/// Playback channel properties.
const PLAYBACK_MUTE: u16 = 0x0002;
const PLAYBACK_MS: u16 = 0x0008;
const PLAYBACK_FXSEND: u16 = 0x000b;

/// Name properties: four records of four ASCII bytes.
const NAME_PROPERTIES: [u16; 4] = [0x0001, 0x0101, 0x0201, 0x0301];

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

/// Serialize the model of `device` into one state blob.
pub fn serialize<D: RmeDevice>(device: &D) -> Vec<u8> {
    let mut records: Vec<Record> = Vec::new();
    let inputs = device.inputs();
    let playbacks = device.playbacks();
    let outputs = device.outputs();

    for (index, channel) in inputs.iter().enumerate() {
        let n = index as u8;
        push_name(&mut records, BLOCK_INPUT, n, &channel.name);
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_PHASE, 0),
            switch(channel.phase),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_MS, 0),
            switch(channel.ms_proc),
        ));
        records.push((
            channel_key(BLOCK_INPUT, n, INPUT_FXSEND, 0),
            f32_value(channel.fx_send_db),
        ));
        if let Some(eq) = &channel.eq {
            records.push((
                channel_key(BLOCK_INPUT, n, INPUT_LOWCUT, 0),
                switch(eq.low_cut_enabled),
            ));
            records.push((
                channel_key(BLOCK_INPUT, n, INPUT_EQ1_GAIN, 0),
                f32_value(eq.bands[0].gain_db),
            ));
        }
        if let Some(dynamics) = &channel.dynamics {
            records.push((
                channel_key(BLOCK_INPUT, n, INPUT_DYNAMICS, 0),
                switch(dynamics.on),
            ));
        }
    }

    for (index, channel) in playbacks.iter().enumerate() {
        let n = index as u8;
        push_name(&mut records, BLOCK_PLAYBACK, n, &channel.name);
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_MS, 0),
            switch(channel.ms_proc),
        ));
        records.push((
            channel_key(BLOCK_PLAYBACK, n, PLAYBACK_FXSEND, 0),
            f32_value(channel.fx_send_db),
        ));
    }

    for (index, channel) in outputs.iter().enumerate() {
        let n = index as u8;
        push_name(&mut records, BLOCK_OUTPUT, n, &channel.name);
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_MUTE, 0),
            switch(channel.mute),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_FXRETURN, 0),
            f32_value(channel.fx_return_db),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_TALKBACK, 0),
            switch(channel.talkback),
        ));
        records.push((
            channel_key(BLOCK_OUTPUT, n, OUTPUT_PHASE, 0),
            switch(channel.phase_l),
        ));
        if let Some(eq) = &channel.eq {
            records.push((
                channel_key(BLOCK_OUTPUT, n, OUTPUT_LOWCUT, 0),
                switch(eq.low_cut_enabled),
            ));
        }
        if let Some(dynamics) = &channel.dynamics {
            records.push((
                channel_key(BLOCK_OUTPUT, n, OUTPUT_DYNAMICS, 0),
                switch(dynamics.on),
            ));
        }
        // The output fader exists for the left channel of each stereo pair.
        if index % 2 == 0 {
            records.push((fader_key(n, 0), f32_value(linear_to_db(channel.volume))));
            records.push((fader_key(n, 1), f32_value(pan_to_unit(channel.balance))));
        }
    }

    // Mixer cells: one level and one pan per source and output block.
    let output_blocks = outputs.len();
    for (index, channel) in inputs.iter().enumerate() {
        push_cells(
            &mut records,
            index as u8,
            &channel.volumes,
            &channel.pans,
            output_blocks,
        );
    }
    let offset = inputs.len();
    for (index, channel) in playbacks.iter().enumerate() {
        push_cells(
            &mut records,
            (offset + index) as u8,
            &channel.volumes,
            &channel.pans,
            output_blocks,
        );
    }

    records.sort_by(|a, b| a.0.cmp(&b.0));
    records.dedup_by(|a, b| a.0 == b.0);
    encode_records(&records)
}

fn push_cells(
    records: &mut Vec<Record>,
    src: u8,
    volumes: &[f32],
    pans: &[i8],
    output_blocks: usize,
) {
    for pair in 0..volumes.len().min((output_blocks + 1) / 2) {
        let level = linear_to_db(volumes[pair]);
        let pan = pan_to_unit(pans.get(pair).copied().unwrap_or(0));
        for block in [pair * 2, pair * 2 + 1] {
            if block >= output_blocks {
                continue;
            }
            records.push((cell_key(src, block as u8, 0, 0), f32_value(level)));
            records.push((cell_key(src, block as u8, 1, 0), f32_value(pan)));
        }
    }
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
